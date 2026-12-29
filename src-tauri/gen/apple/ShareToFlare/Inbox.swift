import Foundation

/// The one place that this extension and the app both reach. The app reads a
/// text from it and deletes it once its page has it (`src-tauri/src/shared.rs`).
enum Inbox {
  /// More than anyone shares before opening the app.
  private static let most = 10
  /// None of them is dropped for a new one.
  struct Full: Error {}

  static func leave(_ shared: SharedText) throws {
    guard let group = Bundle.main.object(forInfoDictionaryKey: "FlareAppGroup") as? String,
      let container = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: group)
    else { throw CocoaError(.fileNoSuchFile) }
    try leave(shared, in: container, at: Date())
  }
  static func leave(_ shared: SharedText, in container: URL, at now: Date) throws {
    let files = FileManager.default
    var inbox = container.appendingPathComponent("Shared", isDirectory: true)
    try files.createDirectory(at: inbox, withIntermediateDirectories: true)
    var values = URLResourceValues()
    values.isExcludedFromBackup = true
    try inbox.setResourceValues(values)

    let waiting = try files.contentsOfDirectory(atPath: inbox.path).filter { $0.hasSuffix(".json") }
    if waiting.count >= most { throw Full() }

    // Its time comes first in the name, so that the app takes them in order.
    let time = String(format: "%015lld", Int64(now.timeIntervalSince1970 * 1000))
    let file = inbox.appendingPathComponent("\(time)-\(UUID().uuidString).json")
    var options: Data.WritingOptions = .atomic
    #if os(iOS)
      options.insert(.completeFileProtection)
    #endif
    try JSONEncoder().encode(shared).write(to: file, options: options)
  }
}
