import Foundation
import PDFKit
import UniformTypeIdentifiers

/// The text of what another app shared. All of it is untrusted: only its kind
/// and size are looked at, never its name or where the other app keeps it.
struct SharedText: Encodable {
  let text: String
  /// There was more text than this.
  let more: Bool
  /// Pages of a PDF without text, such as scanned ones.
  var empty = 0
  /// Something else came along, such as a picture. Only for the sheet.
  var others = false

  private enum CodingKeys: CodingKey { case text, more, empty }

  enum Problem: String, Error {
    case kind = "Flare Desk can take text, text files and PDFs. This is something else."
    case several = "Flare Desk takes one text or file at a time. Share them one by one."
    case link =
      "This is only a link, and Flare Desk doesn't open links. Select the text on the page and share that."
    case large = "This PDF is too large for Flare Desk. It can take up to 20 MB."
    case locked = "This PDF needs a password, so Flare Desk can't read it."
    case picture =
      "This PDF has no text, only pictures. Take a screenshot and use a photo in Flare Desk instead."
    case encoding =
      "Flare Desk can't read how this file stores its text. Open the file, select the text and share that."
    case empty = "There is no text in this."
    case failed = "The text couldn't be read. Try again."
  }

  // The app keeps 20,000 characters, and tidies them. These are its limits here,
  // so that this small process never holds much. A character is a Unicode one,
  // of at most 4 bytes: what a person sees as one can be thousands of them.
  // `MAX_BYTES` in `src-tauri/src/shared.rs` has room for all of them.
  private static let characters = 40_000
  private static let bytes = 200_000
  private static let largestPDF = 20 * 1024 * 1024
  private static let largestArchive = 5 * 1024 * 1024

  #if os(iOS)
    private static let pageResults = NSExtensionJavaScriptPreprocessingResultsKey
  #else
    // Only for scripts/test-share.sh, which runs on a Mac.
    private static let pageResults = "NSExtensionJavaScriptPreprocessingResultsKey"
  #endif

  static func find(
    in items: [NSExtensionItem], _ done: @escaping (Result<SharedText, Problem>) -> Void
  ) {
    let shared = items.flatMap { $0.attachments ?? [] }
    func all(_ types: UTType...) -> [NSItemProvider] {
      shared.filter { one in
        types.contains { one.hasItemConformingToTypeIdentifier($0.identifier) }
      }
    }
    if let page = all(.propertyList).first {
      // What page.js found on the page that is open in Safari.
      page.loadItem(forTypeIdentifier: UTType.propertyList.identifier) { found, _ in
        let results =
          (found as? NSDictionary)?[pageResults] as? NSDictionary
        done(cut(results?["text"] as? String ?? "", more: results?["more"] as? Bool ?? false))
      }
      return
    }
    let texts = all(.pdf, .plainText)
    if texts.count > 1 { return done(.failure(.several)) }
    // A link that comes with a text is no loss.
    let links = all(.url).filter { !$0.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) }
    let others = shared.contains { one in !texts.contains(one) && !links.contains(one) }
    let done = { (found: Result<SharedText, Problem>) in
      done(
        found.map {
          SharedText(text: $0.text, more: $0.more, empty: $0.empty, others: others)
        })
    }
    if let pdf = all(.pdf).first {
      load(pdf, .pdf) { file, size in
        done(readPDF(file, size: size))
      } failed: {
        done(.failure(.failed))
      }
    } else if let text = texts.first {
      load(text, .plainText) { file, size in
        if isArchive(file) && size <= largestArchive { loadString(text, done) } else {
          done(readText(file, size: size))
        }
      } failed: {
        done(.failure(.failed))
      }
    } else if !links.isEmpty {
      // Some apps send words along with a link, such as its title.
      let words = items.compactMap { $0.attributedContentText?.string }.joined(separator: "\n")
      let found = cut(words, more: false)
      if case .success = found { done(found) } else { done(.failure(.link)) }
    } else {
      done(.failure(.kind))
    }
  }

  /// iOS copies the item to a file of its own and deletes that afterwards.
  private static func load(
    _ item: NSItemProvider, _ type: UTType, read: @escaping (URL, Int) -> Void,
    failed: @escaping () -> Void
  ) {
    item.loadFileRepresentation(forTypeIdentifier: type.identifier) { file, _ in
      let values = try? file?.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey])
      guard let file = file, values?.isRegularFile == true, let size = values?.fileSize else {
        return failed()
      }
      read(file, size)
    }
  }

  /// Safari shares a selection as a string in memory. As a file, iOS gives the
  /// archive of that string, not its text.
  private static func isArchive(_ file: URL) -> Bool {
    let start = try? FileHandle(forReadingFrom: file).read(upToCount: 8)
    return start == Data("bplist00".utf8)
  }
  /// Takes only a string. For anything else, such as the address of a file that
  /// the other app names, the answer is no.
  private static func loadString(
    _ item: NSItemProvider, _ done: @escaping (Result<SharedText, Problem>) -> Void
  ) {
    item.loadItem(forTypeIdentifier: UTType.plainText.identifier) { found, _ in
      let text = found as? String ?? (found as? NSAttributedString)?.string
      done(text.map { cut($0, more: false) } ?? .failure(.kind))
    }
  }

  static func readText(_ file: URL, size: Int) -> Result<SharedText, Problem> {
    guard let handle = try? FileHandle(forReadingFrom: file),
      let data = try? handle.read(upToCount: bytes)
    else { return .failure(size == 0 ? .empty : .failed) }
    let wide = data.starts(with: [0xFF, 0xFE]) || data.starts(with: [0xFE, 0xFF])
    // Without its mark, a file with zeros is no text.
    if !wide && data.contains(0) { return .failure(.kind) }
    let more = size > data.count
    // The end of the part that was read can be in the middle of a character.
    for left in 0...(more ? 3 : 0) {
      if let text = String(data: data.dropLast(left), encoding: wide ? .utf16 : .utf8) {
        return cut(text, more: more)
      }
    }
    // An older encoding. The file doesn't say which, and a guess would garble it.
    return .failure(.encoding)
  }

  static func readPDF(_ file: URL, size: Int) -> Result<SharedText, Problem> {
    if size > largestPDF { return .failure(.large) }
    guard let document = PDFDocument(url: file) else { return .failure(.failed) }
    if document.isLocked { return .failure(.locked) }
    var text = ""
    var count = 0
    var empty = 0
    for number in 0..<document.pageCount {
      if count > characters { return cut(text, more: true, empty: empty) }
      autoreleasepool {
        let page = document.page(at: number)?.string ?? ""
        if isBlank(page) { empty += 1 }
        count += page.unicodeScalars.count
        text += page + "\n\n"
      }
    }
    if empty == document.pageCount { return .failure(.picture) }
    return cut(text, more: false, empty: empty)
  }

  /// Nothing that a person could see, so the app would find no text in it.
  private static func isBlank(_ text: String) -> Bool {
    text.unicodeScalars.allSatisfy {
      $0.properties.isWhitespace || $0.properties.isDefaultIgnorableCodePoint
        || $0.properties.generalCategory == .control || $0 == "\u{2800}"
    }
  }

  private static func cut(_ text: String, more: Bool, empty: Int = 0) -> Result<
    SharedText, Problem
  > {
    let part = text.unicodeScalars.prefix(characters)
    if isBlank(String(part)) { return .failure(.empty) }
    let cut = part.endIndex < text.unicodeScalars.endIndex
    return .success(SharedText(text: String(part), more: more || cut, empty: empty))
  }

  /// What the sheet says once the text waits. It names all that is missing.
  var said: String {
    var said = [
      more
        ? "The first part is waiting in Flare Desk. The rest was too long."
        : "The text is waiting in Flare Desk."
    ]
    if empty > 0 {
      let pages = empty == 1 ? "1 page has" : "\(empty) pages have"
      said.append("\(pages) no text and may be scanned. For those, use a photo in Flare Desk.")
    }
    if others { said.append("What you shared with it isn't text, so it was left out.") }
    said.append("Open Flare Desk to use it.")
    return said.joined(separator: "\n\n")
  }
}
