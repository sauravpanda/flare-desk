import Foundation
import PDFKit
import UniformTypeIdentifiers

/// The text of what another app shared. All of it is untrusted: only its kind
/// and size are looked at, never its name or where the other app keeps it.
struct SharedText: Encodable {
  let text: String
  /// There was more text than this.
  let more: Bool

  enum Problem: String, Error {
    case kind = "Flare Desk can take text, text files and PDFs. This is something else."
    case link =
      "This is only a link, and Flare Desk doesn't open links. Select the text on the page and share that."
    case large = "This PDF is too large for Flare Desk. It can take up to 20 MB."
    case locked = "This PDF needs a password, so Flare Desk can't read it."
    case picture =
      "This PDF has no text, only pictures. Take a screenshot and use a photo in Flare Desk instead."
    case empty = "There is no text in this."
    case failed = "The text couldn't be read. Try again."
  }

  // The app keeps 20,000 characters, and tidies them. These are its limits here,
  // so that this small process never holds much.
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
    func first(_ type: UTType) -> NSItemProvider? {
      shared.first { $0.hasItemConformingToTypeIdentifier(type.identifier) }
    }
    if let page = first(.propertyList) {
      // What page.js found on the page that is open in Safari.
      page.loadItem(forTypeIdentifier: UTType.propertyList.identifier) { found, _ in
        let results =
          (found as? NSDictionary)?[pageResults] as? NSDictionary
        done(cut(results?["text"] as? String ?? "", more: results?["more"] as? Bool ?? false))
      }
    } else if let pdf = first(.pdf) {
      load(pdf, .pdf) { file, size in
        done(readPDF(file, size: size))
      } failed: {
        done(.failure(.failed))
      }
    } else if let text = first(.plainText) {
      load(text, .plainText) { file, size in
        if isArchive(file) && size <= largestArchive { loadString(text, done) } else {
          done(readText(file, size: size))
        }
      } failed: {
        done(.failure(.failed))
      }
    } else if first(.url) != nil {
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
    let whole = wide ? data.prefix(data.count & ~1) : data
    let text =
      wide ? String(data: whole, encoding: .utf16) ?? "" : String(decoding: whole, as: UTF8.self)
    return cut(text, more: size > data.count)
  }

  static func readPDF(_ file: URL, size: Int) -> Result<SharedText, Problem> {
    if size > largestPDF { return .failure(.large) }
    guard let document = PDFDocument(url: file) else { return .failure(.failed) }
    if document.isLocked { return .failure(.locked) }
    var text = ""
    for number in 0..<document.pageCount {
      if text.count > characters { return cut(text, more: true) }
      autoreleasepool {
        text += (document.page(at: number)?.string ?? "") + "\n\n"
      }
    }
    if text.allSatisfy(\.isWhitespace) { return .failure(.picture) }
    return cut(text, more: false)
  }

  private static func cut(_ text: String, more: Bool) -> Result<SharedText, Problem> {
    if text.allSatisfy(\.isWhitespace) { return .failure(.empty) }
    let part = text.prefix(characters)
    return .success(SharedText(text: String(part), more: more || part.endIndex < text.endIndex))
  }
}
