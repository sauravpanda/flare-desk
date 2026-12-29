import AppKit
import PDFKit
import UniformTypeIdentifiers

let folder = URL(fileURLWithPath: CommandLine.arguments[1])
var failed = 0
func check(_ name: String, _ right: Bool, _ got: Any = "") {
  print(right ? "ok    \(name)" : "WRONG \(name): \(got)")
  if !right { failed += 1 }
}

func share(_ attachments: [NSItemProvider], words: String? = nil) -> Result<
  SharedText, SharedText.Problem
> {
  let item = NSExtensionItem()
  item.attachments = attachments
  if let words = words { item.attributedContentText = NSAttributedString(string: words) }
  var found: Result<SharedText, SharedText.Problem>?
  SharedText.find(in: [item]) { answer in DispatchQueue.main.async { found = answer } }
  let end = Date() + 20
  while found == nil && Date() < end { RunLoop.main.run(until: Date() + 0.01) }
  if found == nil { check("an answer in time", false) }
  return found ?? .failure(.failed)
}
func gives(
  _ name: String, _ attachments: [NSItemProvider], words: String? = nil, more: Bool = false,
  _ right: (String) -> Bool
) {
  let found = share(attachments, words: words)
  if case .success(let shared) = found {
    return check(name, right(shared.text) && shared.more == more, shared)
  }
  check(name, false, found)
}
func refuses(_ name: String, _ attachments: [NSItemProvider], _ why: SharedText.Problem) {
  let found = share(attachments)
  if case .failure(why) = found { return check(name, true) }
  check(name, false, found)
}
func file(_ name: String, _ content: Data, _ type: UTType) -> [NSItemProvider] {
  let file = folder.appendingPathComponent(name)
  try! content.write(to: file)
  let provider = NSItemProvider()
  provider.registerFileRepresentation(
    forTypeIdentifier: type.identifier, visibility: .all
  ) { done in
    done(file, false, nil)
    return nil
  }
  return [provider]
}
func pdf(_ pages: [String?], password: String? = nil) -> Data {
  let data = NSMutableData()
  var box = CGRect(x: 0, y: 0, width: 612, height: 792)
  var options: [CFString: Any] = [:]
  if let password = password {
    options = [kCGPDFContextUserPassword: password, kCGPDFContextOwnerPassword: password]
  }
  let context = CGContext(
    consumer: CGDataConsumer(data: data)!, mediaBox: &box, options as CFDictionary)!
  NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: false)
  for page in pages {
    context.beginPDFPage(nil)
    if let text = page {
      (text as NSString).draw(
        in: box.insetBy(dx: 50, dy: 50), withAttributes: [.font: NSFont.systemFont(ofSize: 11)])
    } else {
      context.fill([CGRect(x: 100, y: 100, width: 200, height: 200)])
    }
    context.endPDFPage()
  }
  context.closePDF()
  return data as Data
}

gives("selected text", [NSItemProvider(object: "Eggs\nTea" as NSString)]) { $0 == "Eggs\nTea" }
// Safari shares a selection like this.
func inMemory(_ text: NSSecureCoding) -> [NSItemProvider] {
  [NSItemProvider(item: text, typeIdentifier: UTType.plainText.identifier)]
}
gives("text selected in Safari", inMemory("Eggs\nTea" as NSString)) { $0 == "Eggs\nTea" }
gives("styled text", inMemory(NSAttributedString(string: "Eggs"))) { $0 == "Eggs" }
gives(
  "the start of a long selection", inMemory(String(repeating: "a", count: 50_000) as NSString),
  more: true
) { $0.count == 40_000 }
refuses("only spaces selected", inMemory(" \n" as NSString), .empty)
refuses("an archive that isn't text", file("g.txt", Data("bplist00x".utf8), .plainText), .kind)
gives("a text file", file("a.txt", Data("Zoë: 5 €".utf8), .plainText)) { $0 == "Zoë: 5 €" }
gives("UTF-16", file("b.txt", "Zoë".data(using: .utf16)!, .plainText)) { $0 == "Zoë" }
gives(
  "the start of a huge text", file("c.txt", Data(repeating: 97, count: 5_000_000), .plainText),
  more: true
) { $0.count == 40_000 }
refuses("a file that only claims to be text", file("d.txt", Data([1, 0, 2, 0]), .plainText), .kind)
refuses("an empty file", file("e.txt", Data(), .plainText), .empty)
refuses("only spaces", file("f.txt", Data(" \n\n ".utf8), .plainText), .empty)

gives("a PDF", file("a.pdf", pdf(["Plant beans", "Bring gloves"]), .pdf)) {
  $0.contains("Plant beans") && $0.contains("Bring gloves")
}
let long = Array(repeating: String(repeating: "The boat left early. ", count: 150), count: 30)
gives("the start of a long PDF", file("b.pdf", pdf(long), .pdf), more: true) {
  $0.count == 40_000
}
refuses("a PDF of pictures", file("c.pdf", pdf([nil, nil]), .pdf), .picture)
refuses("a PDF with a password", file("d.pdf", pdf(["secret"], password: "x"), .pdf), .locked)
refuses("a broken PDF", file("e.pdf", Data("%PDF-nonsense".utf8), .pdf), .failed)
refuses("a large PDF", file("f.pdf", Data(count: 20 * 1024 * 1024 + 1), .pdf), .large)

gives("a PDF with a scanned page", file("h.pdf", pdf(["Plant beans", nil]), .pdf)) {
  $0.contains("Plant beans")
}
if case .success(let mixed) = share(file("i.pdf", pdf([nil, "Beans", nil]), .pdf)) {
  check("the scanned pages are counted", mixed.empty == 2, mixed)
  check("the sheet names them", mixed.said.contains("2 pages have no text"), mixed.said)
  check("the sheet names nothing else", !mixed.said.contains("left out"), mixed.said)
} else {
  check("a PDF with scanned pages", false)
}

let link = NSItemProvider(object: NSURL(string: "https://flare.invalid/page")!)
refuses("a link", [link], .link)
gives("the words with a link", [link], words: "Harbour news") { $0 == "Harbour news" }
let results = ["NSExtensionJavaScriptPreprocessingResultsKey": ["text": "On the page", "more": true]]
let page = NSItemProvider(
  item: results as NSDictionary, typeIdentifier: UTType.propertyList.identifier)
gives("a page in Safari, not its link", [link, page], more: true) { $0 == "On the page" }
refuses("a picture", file("a.png", Data([1]), .png), .kind)
refuses("nothing", [], .kind)

let (note, plan) = (
  file("j.txt", Data("Note".utf8), .plainText), file("k.pdf", pdf(["Plan"]), .pdf)
)
let picture = file("b.png", Data([1]), .png)
refuses("two texts", note + note, .several)
refuses("a text and a PDF", note + plan, .several)
gives("a text and its link", note + [link]) { $0 == "Note" }
for (name, extra, said) in [("a picture", picture, true), ("a link", [link], false)] {
  let found = try share(note + extra).get()
  check("the sheet and \(name)", found.said.contains("left out") == said, found.said)
}

refuses("an older encoding", file("l.txt", Data([0x5A, 0x6F, 0xEB]), .plainText), .encoding)
// Its bytes are cut in the middle of a character.
for ahead in 0..<4 {
  let text = String(repeating: "a", count: ahead) + String(repeating: "😀", count: 60_000)
  gives("a cut file, \(ahead) ahead", file("m.txt", Data(text.utf8), .plainText), more: true) {
    $0.unicodeScalars.count == 40_000 && !$0.contains("\u{FFFD}")
  }
}
gives(
  "a cut UTF-16 file",
  file("n.txt", String(repeating: "😀", count: 60_000).data(using: .utf16)!, .plainText), more: true
) { $0.unicodeScalars.count == 40_000 && !$0.contains("\u{FFFD}") }
refuses("invisible characters", inMemory("\u{200B}\u{202E}" as NSString), .empty)
// One character for a person, and 100,000 for the app.
let tall = "a" + String(repeating: "\u{301}", count: 100_000)
gives("a tall character", inMemory(tall as NSString), more: true) {
  $0.unicodeScalars.count == 40_000
}
let widest = SharedText(
  text: String(repeating: "\u{1}", count: 40_000), more: true, empty: 1_000_000)
let size = try JSONEncoder().encode(widest).count
check("the longest text fits the app's 512 KB", size <= 512 * 1024, size)

let shared = SharedText(text: "one", more: false)
for minute in 0..<10 {
  let time = Date(timeIntervalSince1970: 1_800_000_000 + Double(minute) * 60)
  try Inbox.leave(shared, in: folder, at: time)
}
do {
  try Inbox.leave(shared, in: folder, at: Date())
  check("a full inbox takes no more", false)
} catch { check("a full inbox takes no more", error is Inbox.Full, error) }
let inbox = folder.appendingPathComponent("Shared")
let names = try FileManager.default.contentsOfDirectory(atPath: inbox.path).sorted()
check("the inbox keeps all 10", names.count == 10, names.count)
check("in order", names[0].hasPrefix("001800000000000-"), names[0])
let left = try JSONSerialization.jsonObject(
  with: Data(contentsOf: inbox.appendingPathComponent(names[0])))
check(
  "as the app reads it", left as? NSDictionary == ["text": "one", "more": false, "empty": 0] as NSDictionary,
  left)
exit(failed == 0 ? 0 : 1)
