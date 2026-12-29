import Foundation

/// The one place that this extension and the app both reach. The app takes a
/// text from it once, and deletes it (`src-tauri/src/shared.rs`).
enum Inbox {
  /// More than anyone shares before opening the app. The oldest go first.
  private static let most = 10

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

    // Its time comes first in the name, so that the app takes them in order.
    let time = String(format: "%015lld", Int64(now.timeIntervalSince1970 * 1000))
    let file = inbox.appendingPathComponent("\(time)-\(UUID().uuidString).json")
    var options: Data.WritingOptions = .atomic
    #if os(iOS)
      options.insert(.completeFileProtection)
    #endif
    try JSONEncoder().encode(shared).write(to: file, options: options)
    let names = try files.contentsOfDirectory(atPath: inbox.path).sorted()
    for old in names.dropLast(most) {
      try? files.removeItem(at: inbox.appendingPathComponent(old))
    }
  }
}
