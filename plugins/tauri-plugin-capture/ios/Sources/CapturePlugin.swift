import AVFoundation
import PhotosUI
import SwiftRs
import Tauri
import UIKit
import UniformTypeIdentifiers
import VisionKit
import WebKit

private struct Limit: Decodable {
  let characters: Int
}

private struct Read: Encodable {
  var pages: [[Line]] = []
  var more = false
}

private enum Source {
  case camera
  case photos
}

private struct Inbox: Encodable {
  let path: String?
}

private enum Stopped: String {
  case cancelled
  case noCamera = "no-camera"
  case refused
  case busy
  case failed
}

/// One use of the camera or the photo picker. Answers once, whatever happens.
/// Everything here but the reading itself is on the main thread.
@available(iOS 15.0, *)
private final class Session: NSObject, VNDocumentCameraViewControllerDelegate,
  PHPickerViewControllerDelegate, UIAdaptivePresentationControllerDelegate
{
  private let invoke: Invoke
  private let characters: Int
  private let ended: () -> Void
  private var answered = false

  init(_ invoke: Invoke, characters: Int, ended: @escaping () -> Void) {
    self.invoke = invoke
    self.characters = characters
    self.ended = ended
  }

  private func end(_ answer: () -> Void) {
    if answered { return }
    answered = true
    ended()
    answer()
  }
  func stop(_ why: Stopped) {
    end { invoke.reject(why.rawValue, code: why.rawValue) }
  }
  /// From the thread that read. Nothing if a page couldn't be read.
  private func finish(_ read: Read?) {
    DispatchQueue.main.async {
      guard let read = read else { return self.stop(.failed) }
      self.end { self.invoke.resolve(read) }
    }
  }
  private func full(_ read: Read) -> Bool {
    read.pages.joined().reduce(0) { $0 + $1.text.count } >= characters
  }

  // The camera

  func scan() {
    // The Simulator supports the first without having the second.
    guard VNDocumentCameraViewController.isSupported, AVCaptureDevice.default(for: .video) != nil
    else { return stop(.noCamera) }
    switch AVCaptureDevice.authorizationStatus(for: .video) {
    case .authorized: showCamera()
    case .notDetermined:
      AVCaptureDevice.requestAccess(for: .video) { allowed in
        DispatchQueue.main.async { allowed ? self.showCamera() : self.stop(.refused) }
      }
    default: stop(.refused)
    }
  }
  private func showCamera() {
    let camera = VNDocumentCameraViewController()
    camera.delegate = self
    camera.modalPresentationStyle = .fullScreen
    present(camera)
  }
  func documentCameraViewControllerDidCancel(_ camera: VNDocumentCameraViewController) {
    camera.dismiss(animated: true)
    stop(.cancelled)
  }
  func documentCameraViewController(
    _ camera: VNDocumentCameraViewController, didFailWithError error: Error
  ) {
    camera.dismiss(animated: true)
    stop(.failed)
  }
  func documentCameraViewController(
    _ camera: VNDocumentCameraViewController, didFinishWith scan: VNDocumentCameraScan
  ) {
    camera.dismiss(animated: true)
    DispatchQueue.global(qos: .userInitiated).async {
      var read = Read()
      for page in 0..<scan.pageCount {
        if self.full(read) {
          read.more = true
          break
        }
        // Lets go of each picture before the next one.
        guard let lines = autoreleasepool(invoking: { try? Reader.lines(in: scan.imageOfPage(at: page)) })
        else { return self.finish(nil) }
        read.pages.append(lines)
      }
      self.finish(read)
    }
  }

  // Photos

  func pickPhotos() {
    // The system runs this picker outside the app, which gets only what the user
    // chooses. So it needs no access to the photo library.
    var options = PHPickerConfiguration()
    options.filter = .images
    options.selectionLimit = 10
    options.selection = .ordered
    options.preferredAssetRepresentationMode = .current
    let picker = PHPickerViewController(configuration: options)
    picker.delegate = self
    present(picker)
    // Swiping the sheet away doesn't always reach the picker's own delegate.
    picker.presentationController?.delegate = self
  }
  func presentationControllerDidDismiss(_ controller: UIPresentationController) {
    stop(.cancelled)
  }
  func picker(_ picker: PHPickerViewController, didFinishPicking results: [PHPickerResult]) {
    picker.presentationController?.delegate = nil
    picker.dismiss(animated: true)
    if results.isEmpty { return stop(.cancelled) }
    read(results.map(\.itemProvider)[...], Read())
  }
  private func read(_ photos: ArraySlice<NSItemProvider>, _ before: Read) {
    var read = before
    guard let photo = photos.first else { return finish(read) }
    if full(read) {
      read.more = true
      return finish(read)
    }
    // The system deletes the file once this returns.
    let loading = photo.loadFileRepresentation(forTypeIdentifier: UTType.image.identifier) {
      file, _ in
      guard let file = file,
        let lines = autoreleasepool(invoking: { try? Reader.lines(at: file) })
      else { return self.finish(nil) }
      read.pages.append(lines)
      self.read(photos.dropFirst(), read)
    }
    // A photo that is only in iCloud, on a bad connection. Too late does nothing.
    DispatchQueue.global().asyncAfter(deadline: .now() + 60) { loading.cancel() }
  }

  private func present(_ controller: UIViewController) {
    guard let from = invoke.presentingViewController(), from.presentedViewController == nil else {
      return stop(.busy)
    }
    from.present(controller, animated: true)
  }
}

class CapturePlugin: Plugin {
  // A `Session`, which this can't say: Cargo alone builds this for iOS 13 too.
  private var session: AnyObject?

  @objc public func scan(_ invoke: Invoke) { start(invoke, .camera) }
  @objc public func photos(_ invoke: Invoke) { start(invoke, .photos) }

  /// Where the share extension leaves texts, if this build has one.
  @objc public func inbox(_ invoke: Invoke) {
    let group = Bundle.main.object(forInfoDictionaryKey: "FlareAppGroup") as? String
    let container = group.flatMap {
      FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: $0)
    }
    invoke.resolve(Inbox(path: container?.appendingPathComponent("Shared").path))
  }

  private func start(_ invoke: Invoke, _ source: Source) {
    DispatchQueue.main.async {
      guard self.session == nil else {
        return invoke.reject(Stopped.busy.rawValue, code: Stopped.busy.rawValue)
      }
      guard #available(iOS 15.0, *), let limit = try? invoke.parseArgs(Limit.self) else {
        return invoke.reject(Stopped.failed.rawValue, code: Stopped.failed.rawValue)
      }
      let session = Session(invoke, characters: limit.characters) { self.session = nil }
      self.session = session
      switch source {
      case .camera: session.scan()
      case .photos: session.pickPhotos()
      }
    }
  }
}

@_cdecl("init_plugin_capture")
func initPlugin() -> Plugin {
  return CapturePlugin()
}
