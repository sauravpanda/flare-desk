# Flare Desk

An experimental, local-first AI assistant for desktop, iOS and Chrome. It runs open models on your own device with [Flare](https://github.com/sauravpanda/flarellm), an inference engine written in Rust, answers questions about folders you share, and saves only the notes you approve. There is no account, no analytics and no cloud model.

> **Early alpha (v0.1.0).** You build it from source; there are no signed releases yet. It runs small models that make mistakes. Read [Limits](#limits) before relying on it.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/chat-dark.png" />
  <img src="docs/screenshots/chat-light.png" alt="Flare Desk showing a conversation about planning a Saturday, with the conversation list on the left and the message box below" />
</picture>

_The interface in the browser preview. The reply is scripted demo text, not model output._

## What works today

- **Chat:** replies stream, and you can stop, retry and set your own instructions. A reply that stops at its length limit says so. Conversations are saved on the device.
- **Models:** download one of three Qwen3 models in the app, or use a Flare server on the same computer.
- **Folders (desktop):** share a folder and ask about its text files. If your question names one file, the app opens it for the model. Otherwise the model can list, search and read.
- **Notes (desktop):** choose **Save as note** under an answer, edit it, and approve it. The model can also propose a note. Nothing is written until you approve it.
- **Web pages (Chrome):** attach a page or the text you selected, check it, then ask about it.
- **Recovery:** after a crash, unfinished work is marked interrupted and runs again only if you choose Retry. If the app stopped while saving a note, it helps you check whether the note was saved.
- **Your data (desktop):** export and import your history, and view a diagnostic report before you save it.

## In developer builds only

`npm run tauri dev` makes a developer (debug) build. Release builds don't contain the features below. **None of them has been tried with a real phone paired to a laptop, or with a real Google account.** So far they have been tested with automated tests, simulated services, the iOS Simulator and an Android emulator.

- **iPhone companion.** Pair an iPhone with your laptop over [Tailscale](https://tailscale.com). On the phone you can then:
  - see the laptop's tasks, start new ones and stop them;
  - ask about a folder, if you allowed it for that phone on the laptop;
  - approve a new note that the model proposed, with Face ID or the passcode, once you have allowed that on the laptop.

  The laptop side also has to be started with `FLARE_DESK_PHONE_ACCESS=1`. Read [Testing on a real iPhone](docs/real-device-test.md) first: using Tailscale's HTTPS puts the laptop's Tailscale name in a public log for good.

- **Gmail (macOS).** Connect one account with read-only access and ask about your mail. Not tried with a real account yet. The app finds the emails, and the model has no tools while it reads them. The text of emails isn't stored, but the conversation keeps the answer and each email's sender, subject and date. Check the answers: in a [test with made-up mail](docs/gmail.md#results), both models got some wrong, and the Fast one repeated an order planted in an email. A stranger's email can mislead the model. The app uses [Google's MCP server](docs/gmail-mcp.md), which keeps some mail back, so "nothing found" isn't certain. You need [your own Google Cloud project](docs/gmail-setup.md). Two [questions about storing answers](docs/gmail.md#googles-rules-for-ai-tools) are open before any release.
- **Phone control (Android).** A developer screen can read the screen and tap, type and swipe. The model can't use it. See [Phone control](docs/phone-control.md).

## Quick start

Install Node.js 22.12 or newer, Rust 1.94 or newer, and your platform's [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/). Then clone this repository and run:

```sh
npm install
npm run tauri dev
```

If no Flare server is running, the app asks where to run the model. Choose **Run a model on this computer** and download one of the [models](#models). You can change this later in Settings.

<details>
<summary>Use a Flare server instead</summary>

In a separate [flarellm](https://github.com/sauravpanda/flarellm) checkout, with a supported GGUF model already downloaded:

```sh
cargo run --release -p flarellm-server --bin flare-server -- \
  --host 127.0.0.1 \
  --port 8080 \
  --model /absolute/path/to/model.gguf
```

Keep `--host 127.0.0.1`: the server otherwise listens on every network interface. Then open Settings in Flare Desk and choose **Test connection**. The default address is `http://127.0.0.1:8080`. Flare Desk doesn't start or manage the server.

Use a server built from flarellm commit [`ac53cb2`](https://github.com/sauravpanda/flarellm/commit/ac53cb2f98a84861cd7753d613352190589f854d) or later. An older one sends the whole reply at the end and keeps working after you stop it.

</details>

To work on the interface alone, run `npm run dev` and open <http://127.0.0.1:1420>. This browser preview can use only a Flare server.

## Platforms

| Platform                                            | Where models run                         | State                                                                                   |
| --------------------------------------------------- | ---------------------------------------- | --------------------------------------------------------------------------------------- |
| Desktop                                             | Flare server (default) or inside the app | Alpha. Developed and tested on macOS. Windows and Linux are untested.                   |
| [iOS](#ios-experimental)                            | Inside the app (default)                 | Experimental. Tested mainly in the Simulator; speed and memory not measured on a phone. |
| [Android](#android-experimental)                    | Inside the app (default)                 | Experimental. Built in CI and tried in an emulator only.                                |
| [Chrome side panel](#chrome-extension-experimental) | Flare server on the same computer        | Experimental. Unpacked developer build, not in the Chrome Web Store.                    |

Each platform keeps its own history. Nothing syncs between them.

## Models

The app offers three models. Sizes include the tokenizer.

| Choice         | Model             | Download | Tradeoff                                   |
| -------------- | ----------------- | -------- | ------------------------------------------ |
| Fast (default) | Qwen3 0.6B Q8_0   | 651 MB   | Quickest; can lose track on hard questions |
| Better         | Qwen3 1.7B Q4_K_M | 1.1 GB   | Clearer answers, slower replies            |
| Smallest       | Qwen3 0.6B Q4_K_M | 408 MB   | Least storage; slightly less precise       |

In-app models run on the CPU only. You can also load your own Qwen3 model file of up to 1.7B parameters; [On-device models](docs/on-device-models.md) lists the supported formats. A Flare server can run other models that `flarellm` supports.

## Limits

- **Small models make mistakes.** No model has passed the project's [quality gates](docs/quality-gates.md). Check anything that matters.
- **Simple folder questions work; harder ones often don't.** In [recorded runs](docs/quality-gates.md#folder-workflow-real-model-probe), all three in-app models could look up a fact and answer simple questions about a named file. They mostly failed when a question needed a second file, and always at the end of a long one. No person has reviewed these results yet.
- **Notes the model writes by itself are unreliable.** It often invents the contents. **Save as note** uses the answer you already see, so check that answer.
- **Text in a file or web page can steer the model.** In tests, models often followed instructions planted there, and some proposed a note that the file asked for. The approval card names the files that were read and says when you didn't clearly ask for a note. Approve only notes you wanted.
- **Little context.** In-app models have 2,048 tokens on a computer for the instructions, conversation and reply together. On a phone it is 512, or 1,024 with the Fast or Smallest model on an iPhone with at least 6 GB of memory. Older messages are dropped to fit. Replies are at most 512 tokens (256 on a phone), and long chats answer more slowly.

## Privacy

- **Chat stays on your device.** Messages go to the in-app engine or to a server at `localhost` or `127.0.0.1`. Other addresses are rejected.
- **Model downloads start only when you ask.** They fetch the files listed in [`src-tauri/models.json`](src-tauri/models.json) from Hugging Face over HTTPS.
- **Folder access is narrow.** The model sees only the folder you share and loses access when you stop sharing. It can't run commands or write anything except a note you approved.
- **The Chrome extension reads a page only when you attach it.**
- **Replies can't load remote content.** Images aren't fetched, and links are shown as text.
- **History is not encrypted.** On iOS it can be part of device backups. Deleting a conversation also deletes its attachments and task records, but not copies in existing backups.

The two connections in [developer builds](#in-developer-builds-only) work differently: a paired phone receives the laptop's conversations over your Tailscale network, and Gmail connects to Google. [Device pairing](docs/device-pairing.md) and [Reading Gmail](docs/gmail.md) say what is sent and kept.

## Chrome extension (experimental)

The same chat in Chrome's side panel. It needs Chrome 116 or later and a running [Flare server](#quick-start).

```sh
npm ci
npm run build:extension
```

1. Open `chrome://extensions` and enable **Developer mode**.
2. Click **Load unpacked** and select this repository's `dist-extension` folder.
3. Pin Flare Desk and click its toolbar icon to open the panel.
4. In the panel's Settings, test the connection.
5. On a web page, click **Attach page**. If you selected text, only that is attached. Check the preview, then send your message.

Click the toolbar icon again after you switch tabs or go to another site, so that Chrome gives access to that page. An attachment can hold up to 12,000 characters. The panel says when a page has frames it can't read.

**An answer can repeat instructions hidden in a page.** The panel says so under every answer that had a page attached. [Chrome extension](docs/chrome-extension.md) has the test results, permissions and unsupported pages.

## iOS (experimental)

The same app on iPhone and iPad with iOS 15 or later. A short setup downloads one of the [models](#models). After that, chat needs no server or connection. You can also paste an email, a letter or notes, scan them or take them [from a photo](docs/phone-text.md), and have [their key points highlighted, get them explained in easy words or get a draft answer](docs/on-device-models.md#texts-on-the-phone). Check the result: small models get details wrong, and one can repeat a scam that is planted in a text. Folders can't be shared on the phone itself. Leaving the app interrupts a running reply; the text so far is kept.

Building needs a Mac with Xcode. The project is in `src-tauri/gen/apple`.

```sh
npm run tauri ios build -- --debug --target aarch64-sim   # Simulator app
npm run tauri ios dev                                      # Live reload in a simulator
```

## Android (experimental)

The same app, with models running on the device. [Mobile feasibility](docs/mobile-feasibility.md#8-android-toolchain-and-build-2026-12-22-flare-desk) lists the SDK, NDK and JDK setup. Then run `npm run tauri android dev`. Pairing with a laptop is for iPhones only.

## Development

```sh
npm test                 # Unit tests
npm run test:quality     # Tests for the quality gate checker and Serve probe
npm run build            # Type checking and production frontend build
npx playwright install chromium
npm run test:e2e         # Browser flows with a simulated server and native bridge
npm run test:extension   # Builds and tests the Chrome extension
cargo test --locked --manifest-path src-tauri/Cargo.toml
scripts/test-share.sh    # The iPhone share extension's code (macOS)
scripts/flare-test-ios.sh  # Flare Test, an iPhone app beside Flare Desk (macOS)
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

- [Task foundations](docs/task-foundations.md): tasks, folder tools, storage and recovery
- [Quality gates](docs/quality-gates.md): how models are tested, and what isn't proven
- [On-device models](docs/on-device-models.md): engine limits and downloads
- [Chrome extension](docs/chrome-extension.md): page capture, permissions and test results
- [Device pairing](docs/device-pairing.md): how a phone and a laptop trust each other, and what a phone may do
- [Testing on a real iPhone](docs/real-device-test.md): the steps nobody has run yet
- [Getting text into the phone app](docs/phone-text.md): scanning and photos, their limits, and what was tested
- [Reading Gmail](docs/gmail.md): how questions about mail work, and test results
- [A Google client for everyone](docs/gmail-shared-client.md): how a build gets one, and what Google asks of its owner
- [Gmail through Google's MCP server](docs/gmail-mcp.md): what Google's rules ask for, and why the app uses it

## Roadmap

The full plan is in [issue #3](https://github.com/sauravpanda/flare-desk/issues/3).

1. **M1, useful local agent (in progress).** Durable tasks, in-app models, folder questions and approved notes work in a first version. Still open: a model that passes the quality gates, and a person's review of the recorded results.
2. **M2, private phone companion (in progress).** Pairing, starting laptop tasks and approving notes are in developer builds. Still open: testing with a real iPhone over Tailscale, a release, and syncing history between devices.
3. **M3, offline iPhone assistant (started).** On-device chat works. Still open: a cold start in airplane mode on a real iPhone, questions about saved notes, and measured speed, memory and heat.
4. **M4, better personal context (not started).** Opt-in document search, and memory you can inspect and edit.

Signed releases are also still to come.

## License

MIT. See [LICENSE](LICENSE).
