# Flare Desk

Your desktop AI. Local by default. Open source.

Flare Desk is an early desktop chat app for [Flare](https://github.com/sauravpanda/flarellm). Built with Tauri 2, React, and TypeScript, it connects to a Flare inference server on your computer.

## What works

- Chat with a local model through Flare's OpenAI-compatible API.
- Streamed response display, stop, error recovery, and retry.
- Saved conversations, search, and deletion.
- Durable native tasks with stable IDs/device ownership, bounded execution, and explicit restart recovery.
- Scoped folder tools (desktop app): share one folder, and the model can list, search and read text files inside it and propose a note you approve before it is written.
- Local server settings, model discovery, and system instructions.
- Desktop app shell and a browser development preview.

On the desktop, this first version uses a separately running Flare server by default; the app can also run a downloaded model in-process (see the iOS section). It does not manage the server process or control desktop apps. File access is limited to a folder you share, is read-only except for approved notes, and is revocable from the composer; whether a given small model uses the tools well is not yet validated (see [task foundations](docs/task-foundations.md)). Flare's current server can buffer generation before delivering its SSE response; token-by-token delivery depends on the server implementation. Stopping a response closes the client request; it may not stop computation in the server.

## Run

Install Node.js 22.12+ (or a newer supported LTS), Rust, and your platform's [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/).

```sh
npm install
npm run tauri dev
```

For the UI alone:

```sh
npm run dev
```

Open http://127.0.0.1:1420. Use Settings → Test connection to check your server.

### Start Flare

In a separate `flarellm` checkout, with a supported GGUF model downloaded:

```sh
cargo run --release -p flarellm-server --bin flare-server -- \
  --host 127.0.0.1 \
  --port 8080 \
  --model /absolute/path/to/model.gguf
```

Keep that process running. The default endpoint is `http://127.0.0.1:8080`, and the default model identifier is `flare-local`. Model discovery proves API connectivity, not successful model loading; send a message to verify inference.

## Development

```sh
npm test                 # Protocol, host state machine, storage recovery
npm run test:quality     # Quality gate checker (synthetic fixtures)
npm run build            # Type checking and production frontend build
npx playwright install chromium
npm run test:e2e         # Browser flows with a simulated local server
cargo test --locked --manifest-path src-tauri/Cargo.toml
cargo check --locked --manifest-path src-tauri/Cargo.toml
npm run tauri build     # Native application and platform bundles
```

The UI lives in `src/App.tsx`; the native task host, runtime adapter, and SQLite repository are in `src-tauri/src/`. Typed bridge contracts and the browser/Chrome host are in `src/host/`; the browser API decoder is in `src/api.ts`. The folder tools and their path checks are in `src-tauri/src/tools.rs`. No general filesystem or shell access is exposed. See [task foundations](docs/task-foundations.md) and [quality gates](docs/quality-gates.md) for acceptance coverage, lifecycle guarantees, and remaining work.

## Data and privacy

Desktop conversations, tasks, settings, and events are saved in the native app data directory in SQLite, without encryption. Existing localStorage history migrates with an exact rollback backup. Browser preview and Chrome use separate versioned local storage. Deleting a conversation removes its inline attachments and related task records, clears legacy backup copies, and retains a deletion tombstone. Storage and migration failures are shown in the UI. Native work survives webview reloads; closing the window during a task minimizes it to keep execution alive. Explicit app Quit requires recovery and an explicit retry after restart. Chat requests are restricted to HTTP on `127.0.0.1` or `localhost`; remote endpoints and credentials in URLs are rejected. The desktop content security policy also limits the page's network connections to loopback. Model downloads are opt-in: they start only after you tap Download, fetch only the files pinned in [`src-tauri/models.json`](src-tauri/models.json) over HTTPS from Hugging Face (exact commit URLs, with redirects allowed only to Hugging Face hosts), and run in the native host rather than the page. No analytics, accounts, or remote fonts are included, and there are no automatic downloads. Model-generated images are not fetched, and model-generated links are displayed as text.

## Next milestones

- Managed Flare process lifecycle and model setup.
- Explicitly selected file context with source references.
- Portable export/import and richer task history.
- Opt-in desktop tools with scoped permissions (first slice: one shared folder, reviewed notes; next: more tools and real-model validation).
- Signed release builds and platform testing.

## iOS (experimental)

The same app runs as an iOS app shell (Xcode project in `src-tauri/gen/apple`). On iOS it runs models **on the device** by default: the [flarellm](https://github.com/sauravpanda/flarellm) engine is linked into the app (`flarellm-native`, CPU only, 4 threads on phones), so no server is involved. On first launch a short setup explains this, offers the curated models the engine can run, and downloads the one you pick when you tap Download: **Fast** (Qwen3 0.6B Q8_0, about 651 MB with its tokenizer, the default), **Better** (Qwen3 1.7B Q4_K_M, about 1.1 GB, clearer answers at roughly half the speed) or **Smallest** (Qwen3 0.6B Q4_K_M, about 408 MB). Each choice shows its size and tradeoff, and the 1.1 GB download carries a stronger Wi-Fi note. Downloads run in Rust: they check free storage first, stream to a partial file in the app's data folder, resume with HTTP Range requests after a dropped connection or a pause (including the app going to the background), retry with backoff, and verify each file's size and SHA-256 against the catalog before moving it into place. Cancelling deletes the partial files, and downloaded models are excluded from iCloud backups. Settings lists the models on the device: switch between them, delete one, or download it again. To use a model of your own, open **Use your own model file** in Settings and choose a GGUF model and its `tokenizer.json` from Files; the app imports a copy into its own data folder and loads it right away to check it.

The catalog is data: each entry in `src-tauri/models.json` pins its file URLs, sizes and hashes, and the app refuses entries the engine cannot run (validated in `src-tauri/src/models.rs`), so new models are added there once flarellm can run them.

The engine is a preview: it accepts dense Qwen3 models up to 1.7B parameters with Q8_0, Q4_K_M, Q4_0 or F32 weights, and a 512-token context shared by the conversation and the reply (older turns are dropped to fit). Desktop keeps the loopback HTTP runtime as its default; **On this device** in Settings opts in to the same in-process engine. The HTTP runtime still only talks to `localhost`/`127.0.0.1` (in the iOS Simulator, that is the Mac).

```sh
npm run tauri ios build -- --debug --target aarch64-sim   # Simulator .app in src-tauri/gen/apple/build/arm64-sim
npm run tauri ios dev                                      # Live-reload in a simulator
```

Phones (≤600px wide) get a drawer for conversations, 44pt touch targets, safe-area padding, and a composer that stays above the keyboard. iOS suspends or kills apps in the background, so leaving the foreground interrupts a running response (partial text is kept; retry is explicit), and a killed app is recovered as interrupted on the next launch.

## Android (experimental)

`src-tauri/gen/android` holds the generated Android project; `docs/mobile-feasibility.md` §8 lists the SDK, NDK and JDK setup and the environment to export before `npm run tauri android dev` or `build`. The Android app also carries a **phone actuator**: an accessibility service (`plugins/tauri-plugin-phone`) that can read the screen and tap, type, swipe and open apps when you turn it on under Settings → Accessibility. Today it is reachable only from a developer section in Settings in debug builds; the model cannot use it yet. Android app data (chats, settings, models) is excluded from cloud backup and device-to-device transfer. `docs/phone-control.md` has the permission model, what it can and cannot see, the approval rules that will apply, and what stays out of scope (no shell, no ADB, no background work).

## License

MIT. See [LICENSE](LICENSE).

## Chrome extension (experimental)

Flare Desk also builds as a Chrome side-panel extension. This shares the desktop chat UI and API client; extension history is stored separately in Chrome.

```sh
npm ci
npm run build:extension
```

1. Open `chrome://extensions` in Chrome 116 or later.
2. Enable **Developer mode**, click **Load unpacked**, and select this repository's `dist-extension` folder.
3. Pin Flare Desk and click its toolbar icon to open the panel.
4. Start your local Flare server using the command above. Open panel Settings and test the connection.
5. On a webpage, click **Attach page** or select text and click **Attach selection**. Review or remove the preview, then write a message and send it.

Click the toolbar icon again on a new tab or after navigating to another origin to grant access to that page. The panel never captures page content automatically. Unsent attachments are cleared when tabs change or navigate. Sent context remains part of conversation history until you delete the conversation. URL query parameters and fragments are omitted from context metadata. Review the actual text: pages may contain private information even without those URL components.

The first version reads visible text from the main frame, excluding form controls, editable regions, and hidden elements during full-page extraction. It supports up to 12,000 characters per attachment and asks for a smaller selection if exceeded. This is a character cap, not a guarantee that your model's token context will fit. Chrome internal pages, the Chrome Web Store, local files, PDFs, and iframe-only selections are not supported. No remote browsing permissions or automatic page-reading content scripts are installed. The `activeTab` and `scripting` permissions support explicit capture; `sidePanel` hosts the UI; loopback host permissions connect to the local model server.

Requests run in a module-owned panel service, independently of React and the background service worker. One panel owns execution at a time. Unloading the panel ends its current request; partial text is retained and recovered as interrupted. Reopening allows an explicit retry. The server may continue computing after cancellation. Reopen the panel and use the conversation-history button to resume a conversation. This release does not synchronize desktop and extension history.

```sh
npm run test:extension
# Optional: run with a real Flare server/model already running on port 8080.
FLARE_LIVE=1 npx playwright test tests/extension.spec.ts --grep 'live local model'
```

The extension tests load the built package into an isolated Chromium profile and exercise real script injection on local fixture pages. Model responses are simulated except for the opt-in live test. Toolbar opening and activeTab grants on public sites still need a manual Chrome check before release.

For Chrome Web Store distribution, build the extension, ZIP the **contents** of `dist-extension`, prepare listing screenshots and privacy disclosures, review permission justifications and current store policies, and submit via the developer dashboard. Store publication and review are separate release steps; the extension is currently distributed as an unpacked developer build.

Implementation references: [Chrome side panels](https://developer.chrome.com/docs/extensions/reference/api/sidePanel), [activeTab permissions](https://developer.chrome.com/docs/extensions/develop/concepts/activeTab), and [Playwright extension testing](https://playwright.dev/docs/chrome-extensions).

### Current validation limits

The packaged extension completed a real request against the local SmolLM2 135M Q8 model using Flare’s GGUF vocabulary fallback. The response was incoherent and included raw token markers (`Ġ`, `Ċ`). The live test verifies transport, rendering, and completion only; it does not establish model answer quality. Investigate the engine/tokenizer/model setup before treating this as a usable assistant or publishing a release. The root cause has not been established.
