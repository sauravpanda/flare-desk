import UIKit

/// The sheet that iOS shows for "Flare Desk" in another app's share menu. It
/// takes the text out of what was shared and leaves it for the app. It has no
/// model and never opens a link.
@objc(ShareViewController)
final class ShareViewController: UIViewController {
  private let label = UILabel()
  private let waiting = UIActivityIndicatorView(style: .medium)
  private let button = UIButton(type: .system)

  override func viewDidLoad() {
    super.viewDidLoad()
    view.backgroundColor = .systemBackground
    label.numberOfLines = 0
    label.textAlignment = .center
    label.font = .preferredFont(forTextStyle: .body)
    label.adjustsFontForContentSizeCategory = true
    label.text = "Getting the text…"
    waiting.startAnimating()
    button.titleLabel?.font = .preferredFont(forTextStyle: .headline)
    button.titleLabel?.adjustsFontForContentSizeCategory = true
    button.setTitle("Cancel", for: .normal)
    button.addTarget(self, action: #selector(close), for: .touchUpInside)
    let stack = UIStackView(arrangedSubviews: [waiting, label, button])
    stack.axis = .vertical
    stack.spacing = 20
    stack.translatesAutoresizingMaskIntoConstraints = false
    view.addSubview(stack)
    let margins = view.layoutMarginsGuide
    NSLayoutConstraint.activate([
      stack.leadingAnchor.constraint(equalTo: margins.leadingAnchor),
      stack.trailingAnchor.constraint(equalTo: margins.trailingAnchor),
      stack.centerYAnchor.constraint(equalTo: margins.centerYAnchor),
      button.heightAnchor.constraint(greaterThanOrEqualToConstant: 44),
    ])

    let items = extensionContext?.inputItems.compactMap { $0 as? NSExtensionItem } ?? []
    SharedText.find(in: items) { found in
      DispatchQueue.main.async { self.show(found) }
    }
  }

  private var closed = false
  // Also when the user swipes the sheet away.
  override func viewWillDisappear(_ animated: Bool) {
    super.viewWillDisappear(animated)
    closed = true
  }
  private func show(_ found: Result<SharedText, SharedText.Problem>) {
    // Cancelled meanwhile: then nothing is left for the app.
    if closed { return }
    let said: String
    switch found {
    case .success(let shared):
      do {
        try Inbox.leave(shared)
        said =
          shared.more
          ? "The first part is waiting in Flare Desk. The rest was too long.\n\nOpen Flare Desk to use it."
          : "The text is waiting in Flare Desk.\n\nOpen Flare Desk to use it."
      } catch {
        said = "The text couldn't be saved for Flare Desk. Try again."
      }
    case .failure(let problem): said = problem.rawValue
    }
    waiting.stopAnimating()
    label.text = said
    button.setTitle("Done", for: .normal)
    UIAccessibility.post(notification: .screenChanged, argument: label)
  }
  @objc private func close() {
    closed = true
    extensionContext?.completeRequest(returningItems: nil)
  }
}
