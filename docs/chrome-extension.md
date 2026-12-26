# Chrome extension

The side-panel extension shares the desktop chat interface and API client. It talks to a Flare server on the same computer and keeps its own history in Chrome; nothing syncs with the desktop app. The [README](../README.md#chrome-extension-experimental) has build and install steps.

## Page capture

Click the toolbar icon again on a new tab or after navigating to another origin to grant access to that page. The panel never captures page content automatically. Unsent attachments are cleared when tabs change or navigate. Sent context remains part of conversation history until you delete the conversation. URL query parameters and fragments are omitted from context metadata. Review the actual text: pages may contain private information even without those URL components.

Page capture reads visible text from the main frame, excluding form controls, editable regions, and hidden elements during full-page extraction. It supports up to 12,000 characters per attachment and asks for a smaller selection if exceeded. This is a character cap, not a guarantee that your model's token context will fit. Chrome internal pages, the Chrome Web Store, local files, PDFs, and iframe-only selections are not supported. No remote browsing permissions or automatic page-reading content scripts are installed. The `activeTab` and `scripting` permissions support explicit capture; `sidePanel` hosts the UI; loopback host permissions connect to the local model server.

## Requests and history

Requests run in a module-owned panel service, independently of React and the background service worker. One panel owns execution at a time. Unloading the panel ends its current request; partial text is retained and recovered as interrupted. Reopening allows an explicit retry. An older server may continue computing after cancellation, so a stop is shown as unconfirmed. Reopen the panel and use the conversation-history button to resume a conversation.

## Testing

```sh
npm run test:extension
# Optional: run with a real Flare server/model already running on port 8080.
FLARE_LIVE=1 npx playwright test tests/extension.spec.ts --grep 'live local model'
```

The extension tests load the built package into an isolated Chromium profile and exercise real script injection on local fixture pages. Model responses are simulated except for the opt-in live test. Toolbar opening and activeTab grants on public sites still need a manual Chrome check before release.

## Distribution

For Chrome Web Store distribution, build the extension, ZIP the **contents** of `dist-extension`, prepare listing screenshots and privacy disclosures, review permission justifications and current store policies, and submit via the developer dashboard. Store publication and review are separate release steps; the extension is currently distributed as an unpacked developer build.

Implementation references: [Chrome side panels](https://developer.chrome.com/docs/extensions/reference/api/sidePanel), [activeTab permissions](https://developer.chrome.com/docs/extensions/develop/concepts/activeTab), and [Playwright extension testing](https://playwright.dev/docs/chrome-extensions).

## Validation limits

The packaged extension completed one recorded request against the local SmolLM2 135M Q8 model using Flare’s GGUF vocabulary fallback. The response was incoherent and included raw token markers (`Ġ`, `Ċ`). The live test verifies transport, rendering, and completion only; it does not establish model answer quality. The cause was an older `flare-server` that misread the tokenizer inside the model file; [quality gates](quality-gates.md#evidence-for-this-slice) has the details. The live test has not been repeated with a fixed server, so do that before treating this as a usable assistant or publishing a release.
