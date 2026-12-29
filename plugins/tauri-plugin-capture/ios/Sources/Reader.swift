import ImageIO
import UIKit
import Vision

struct Line: Encodable {
  let text: String
  // From the page's left and top edge (0) to its right and bottom one (1).
  let left: Double
  let right: Double
  let top: Double
  let bottom: Double
}

/// Finds text in pictures, on the device.
@available(iOS 15.0, *)
enum Reader {
  /// The longer side of a picture, in pixels. Enough for a full page of small
  /// print, and little enough for the memory of an older phone.
  private static let longest = 4096

  /// Reads a photo without ever holding it in full size.
  static func lines(at file: URL) throws -> [Line] {
    let options =
      [
        kCGImageSourceCreateThumbnailFromImageAlways: true,
        kCGImageSourceCreateThumbnailWithTransform: true,
        kCGImageSourceShouldCacheImmediately: true,
        kCGImageSourceThumbnailMaxPixelSize: longest,
      ] as CFDictionary
    guard let source = CGImageSourceCreateWithURL(file as CFURL, nil),
      let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options)
    else { throw CocoaError(.fileReadCorruptFile) }
    return try lines(in: image, .up)
  }

  static func lines(in image: UIImage) throws -> [Line] {
    guard let picture = image.cgImage else { throw CocoaError(.fileReadCorruptFile) }
    let orientation: CGImagePropertyOrientation
    switch image.imageOrientation {
    case .down: orientation = .down
    case .left: orientation = .left
    case .right: orientation = .right
    case .upMirrored: orientation = .upMirrored
    case .downMirrored: orientation = .downMirrored
    case .leftMirrored: orientation = .leftMirrored
    case .rightMirrored: orientation = .rightMirrored
    default: orientation = .up
    }
    return try lines(in: picture, orientation)
  }

  private static func lines(
    in image: CGImage, _ orientation: CGImagePropertyOrientation
  ) throws -> [Line] {
    let request = VNRecognizeTextRequest()
    request.recognitionLevel = .accurate
    request.usesLanguageCorrection = true
    let languages = preferred(among: (try? request.supportedRecognitionLanguages()) ?? [])
    if !languages.isEmpty { request.recognitionLanguages = languages }
    // Before iOS 16 it reads the phone's own languages only.
    if #available(iOS 16.0, *) { request.automaticallyDetectsLanguage = true }
    try VNImageRequestHandler(cgImage: image, orientation: orientation).perform([request])
    return (request.results ?? []).compactMap { found in
      guard let text = found.topCandidates(1).first?.string else { return nil }
      let box = found.boundingBox
      return Line(
        text: text, left: box.minX, right: box.maxX, top: 1 - box.maxY, bottom: 1 - box.minY)
    }
  }

  /// The languages the phone is set to that can be read, the first one first.
  private static func preferred(among supported: [String]) -> [String] {
    var languages: [String] = []
    for wanted in Locale.preferredLanguages {
      let match =
        supported.first { wanted == $0 || wanted.hasPrefix($0 + "-") }
        ?? supported.first { $0.split(separator: "-")[0] == wanted.split(separator: "-")[0] }
      if let match = match, !languages.contains(match) { languages.append(match) }
    }
    return languages
  }
}
