# Flare Desk

A local-first AI chat app for desktop, iOS and Chrome. It runs open models on your own device with [Flare](https://github.com/sauravpanda/flarellm), an inference engine written in Rust. There is no account, no analytics and no cloud model.

> **Experimental.** Flare Desk is an early alpha (v0.1.0) for people who are comfortable building from source and trying small models. There are no signed releases yet. Read [Limits](#limits) before relying on it.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/chat-dark.png" />
  <img src="docs/screenshots/chat-light.png" alt="Flare Desk showing a conversation about planning a Saturday, with the conversation list on the left and the message box below" />
</picture>

_The interface in the browser preview. The reply is scripted demo text, not model output._

## What works today

- **Chat** with streamed display, stop, retry and custom instructions. Conversations are saved locally; search matches their titles.
- **Two ways to run a model:** inside the app, or through a Flare server on the same computer.
- **In-app model downloads:** three Qwen3 choices, with pause, resume and checksum verification.
- **Durable tasks:** in the native app, work survives a webview reload. After a crash or quit it is marked interrupted, and nothing reruns without an explicit retry. If it stopped while saving a note, Flare Desk shows what it finds in the folder and asks you whether the note was saved.
- **Folder tools (desktop):** share one folder, and the model can list, search and read text files in it. It can also propose a note, which is written only after you approve it. With the in-app models, looking up a fact works in recorded runs, but the model proposing a note by itself is unreliable. To keep an answer, choose **Save as note** under it: the app prepares the note from the answer, and you edit and approve it before anything is written. See [Limits](#limits).
- **Page context (Chrome):** attach a page or a selection, review the text, then send it.
- **Appearance:** light, dark, or follow the system.

## Quick start

Install Node.js 22.12 or newer, Rust 1.94 or newer, and your platform's [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/). Then clone this repository and run:

```sh
npm install
npm run tauri dev
```

Then choose where the model runs.

**In the app.** Open Settings, choose **On this device**, and download one of the [models](#models). No server is needed.

**With a Flare server.** This is the desktop default. In a separate [flarellm](https://github.com/sauravpanda/flarellm) checkout, with a supported GGUF model already downloaded:

```sh
cargo run --release -p flarellm-server --bin flare-server -- \
  --host 127.0.0.1 \
  --port 8080 \
  --model /absolute/path/to/model.gguf
```

Keep `--host 127.0.0.1`: the server otherwise listens on every network interface. In Flare Desk, use Settings → **Test connection**. A successful test proves only that the server answers, so send a message to check that the model works. The default address is `http://127.0.0.1:8080`.

To work on the interface alone, run `npm run dev` and open <http://127.0.0.1:1420>. The browser preview can use only a Flare server.

## Platforms

| Platform                                            | Where models run                         | Maturity                                                                    |
| --------------------------------------------------- | ---------------------------------------- | --------------------------------------------------------------------------- |
| Desktop                                             | Flare server (default) or inside the app | Alpha. Developed and tested in CI on macOS; Windows and Linux are untested. |
| [iOS](#ios-experimental)                            | Inside the app (default)                 | Experimental. Tested mainly in the Simulator; not yet measured on a phone.  |
| [Chrome side panel](#chrome-extension-experimental) | Flare server on the same computer        | Experimental. Unpacked developer build, not in the Chrome Web Store.        |

Each platform keeps its own history. Nothing syncs between them yet.

## Models

The app offers three models. Sizes include the tokenizer.

| Choice         | Model             | Download | Tradeoff                                   |
| -------------- | ----------------- | -------- | ------------------------------------------ |
| Fast (default) | Qwen3 0.6B Q8_0   | 651 MB   | Quickest; can lose track on hard questions |
| Better         | Qwen3 1.7B Q4_K_M | 1.1 GB   | Clearer answers, slower replies            |
| Smallest       | Qwen3 0.6B Q4_K_M | 408 MB   | Least storage; slightly less precise       |

A download needs its own size plus about 210 MB of free space. You can also load your own GGUF file with its `tokenizer.json`, if it is a dense Qwen3 model of up to 1.7B parameters with Q8_0, Q4_K_M, Q4_0 or F32 weights. In-app inference uses the CPU only.

A Flare server can run other models that `flarellm` supports. See [On-device models](docs/on-device-models.md) for how downloads, verification and the catalog work.

## Limits

- **Limited context on the device.** In-app models have 2,048 tokens on a computer, or 512 on a phone, for the instructions, conversation and reply together. Older turns are dropped to fit, and a reply is at most 512 tokens (256 on a phone). Long chats start each reply more slowly, because the model reads the conversation again every time.
- **Small models make mistakes.** No model has passed the project's [quality gates](docs/quality-gates.md) yet. Check anything that matters.
- **Folder tools are only partly proven.** In a recorded run, all three in-app models looked up a fact in a shared folder and cited the file. None could reliably save a note of its own: they invented its contents without reading anything first, so check every note before you approve it. Text inside a file can also mislead them: every model that read a test file with planted instructions followed them, and three of four times it proposed the note they asked for. Approve only notes you asked for: the approval card names the files the model read and says when your last message doesn't clearly ask for a note. To keep an answer, use **Save as note** under it: the app, not the model, writes the answer and the files it was read from into a file you name and approve. These [results](docs/quality-gates.md#folder-workflow-real-model-probe) still need review by a person.
- **Streaming needs a recent Flare server.** Replies stream and Stop frees the model with `flare-server` built from flarellm commit [`ac53cb2`](https://github.com/sauravpanda/flarellm/commit/ac53cb2f98a84861cd7753d613352190589f854d) or later. An older server sends the whole reply at the end and keeps working after a stop. The app can't tell which one it is talking to, so it always reports a stopped server reply as unconfirmed. In-app models stream and confirm the stop.
- **The app does not start or manage a Flare server** for you.

## Privacy

- **Chat stays on your device.** Messages go to the in-app engine or to a server at `localhost` or `127.0.0.1`. Other addresses are rejected.
- **Downloads are the exception, and you start them.** They fetch only the files pinned in [`src-tauri/models.json`](src-tauri/models.json), over HTTPS from Hugging Face.
- **Folder access is narrow.** The model sees only the folder you share, cannot write anything except a note you approved, and loses access when you stop sharing. There is no shell or general file access.
- **Page capture is manual.** The Chrome extension reads a page only when you attach it.
- **Replies cannot load remote content.** Images in replies are not fetched, and links are shown as text.
- **History is not encrypted.** The native app uses a SQLite file in its data folder; the browser preview and extension use browser storage. On iOS, history can be included in device backups, while downloaded models are excluded.

Deleting a conversation also removes its attachments and task records. It keeps a marker that the conversation was deleted, and it does not reach existing system backups. [Task foundations](docs/task-foundations.md) covers storage, migration and recovery in detail.

## Development

```sh
npm test                 # Unit tests
npm run test:quality     # Tests for the quality gate checker and Serve probe
npm run build            # Type checking and production frontend build
npx playwright install chromium
npm run test:e2e         # Browser flows with a simulated server and native bridge
npm run test:extension   # Builds and tests the Chrome extension
cargo test --locked --manifest-path src-tauri/Cargo.toml
scripts/test-alone.sh    # Rust tests that start another process, run one at a time
cargo check --locked --manifest-path src-tauri/Cargo.toml
npm run tauri build      # Native application and platform bundles
```

| Path                   | What is there                                            |
| ---------------------- | -------------------------------------------------------- |
| `src/`                 | React interface; `src/App.tsx` is the main screen        |
| `src/host/`            | Typed bridge to the native host, and the browser host    |
| `src-tauri/src/`       | Rust host: tasks, storage, runtimes, downloads and tools |
| `src-tauri/gen/apple/` | Xcode project for iOS                                    |
| `extension/`           | Chrome manifest and background script                    |

Further reading:

- [Task foundations](docs/task-foundations.md): task lifecycle, folder tools, storage and recovery
- [Quality gates](docs/quality-gates.md): how models are evaluated, and what has not been validated
- [On-device models](docs/on-device-models.md): engine limits, downloads and the catalog
- [Reading Gmail](docs/gmail.md): the design for read-only mail, of which debug builds have the sign-in, and [how to connect it](docs/gmail-setup.md)
- [Chrome extension](docs/chrome-extension.md): page capture, permissions, testing and distribution

## Roadmap

The full plan is in [issue #3](https://github.com/sauravpanda/flare-desk/issues/3).

1. **M1, useful local agent (in progress).** Durable tasks, folder tools and in-app model setup have a first version. Still to come: a folder workflow proven with a real model, and model quality checks.
2. **M2, private phone companion.** The iOS app shell exists. Still to come: pairing a phone with your laptop over Tailscale, and syncing tasks and conversations.
3. **M3, offline iPhone assistant.** On-device chat works. Still to come: an airplane-mode cold start on a physical iPhone, saved-note summaries, and measured speed, memory and heat.
4. **M4, better personal context.** Opt-in document search, and memory you can inspect and edit.

Signed releases are also still to come.

## Chrome extension (experimental)

The extension puts the same chat in Chrome's side panel. It needs Chrome 116 or later and a running [Flare server](#quick-start).

```sh
npm ci
npm run build:extension
```

1. Open `chrome://extensions` and enable **Developer mode**.
2. Click **Load unpacked** and select this repository's `dist-extension` folder.
3. Pin Flare Desk and click its toolbar icon to open the panel.
4. In the panel's Settings, test the connection.
5. On a webpage, click **Attach page**, or select text and click **Attach selection**. Review the preview, then send your message.

An attachment can hold up to 12,000 characters. Click the toolbar icon again after switching tabs or moving to another site, so Chrome grants access to that page. [Chrome extension](docs/chrome-extension.md) covers permissions, unsupported pages, testing and store distribution.

## iOS (experimental)

The same app runs on iPhone and iPad (iOS 15 or later), with models running on the device by default. On first launch, a short setup offers the [three models](#models) and downloads the one you pick. After that, chat needs no server or connection. Folder tools are not available on iOS.

Building needs a Mac with Xcode. The Xcode project is in `src-tauri/gen/apple`.

```sh
npm run tauri ios build -- --debug --target aarch64-sim   # Simulator .app in src-tauri/gen/apple/build/arm64-sim
npm run tauri ios dev                                      # Live-reload in a simulator
```

Phones (≤600px wide) get a drawer for conversations, 44pt touch targets, safe-area padding, and a composer that stays above the keyboard. iOS suspends or kills apps in the background, so leaving the foreground interrupts a running response (partial text is kept; retry is explicit), and a killed app is recovered as interrupted on the next launch.

## Android (experimental)

`src-tauri/gen/android` holds the generated Android project; `docs/mobile-feasibility.md` §8 lists the SDK, NDK and JDK setup and the environment to export before `npm run tauri android dev` or `build`. The Android app also carries a **phone actuator**: an accessibility service (`plugins/tauri-plugin-phone`) that can read the screen and tap, type, swipe and open apps when you turn it on under Settings → Accessibility. Today it is reachable only from a developer section in Settings in debug builds; the model cannot use it yet. Android app data (chats, settings, models) is excluded from cloud backup and device-to-device transfer. `docs/phone-control.md` has the permission model, what it can and cannot see, the approval rules that will apply, and what stays out of scope (no shell, no ADB, no background work).

## License

MIT. See [LICENSE](LICENSE).
