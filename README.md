# Flare Desk

Your desktop AI. Local by default. Open source.

Flare Desk is an early desktop chat app for [Flare](https://github.com/sauravpanda/flarellm). Built with Tauri 2, React, and TypeScript, it connects to a Flare inference server on your computer.

## What works

- Chat with a local model through Flare's OpenAI-compatible API.
- Streamed response display, stop, error recovery, and retry.
- Saved conversations, search, and deletion.
- Local server settings, model discovery, and system instructions.
- Desktop app shell and a browser development preview.

This first version requires a separately running Flare server. It does not yet download models, manage the server process, read files, or control desktop apps. Flare's current server can buffer generation before delivering its SSE response; token-by-token delivery depends on the server implementation. Stopping a response closes the client request; it may not stop computation in the server.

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
npm test                 # Protocol, endpoint validation, storage recovery
npm run build            # Type checking and production frontend build
npx playwright install chromium
npm run test:e2e         # Browser flows with a simulated local server
cargo check --manifest-path src-tauri/Cargo.toml
npm run tauri build     # Native application and platform bundles
```

The UI lives in `src/App.tsx`; the local API client and streaming decoder in `src/api.ts`. Tauri configuration and the Rust entry point are in `src-tauri/`. No filesystem or shell plugins are enabled.

## Data and privacy

Conversations and settings are saved in the app webview's local storage, without encryption. The browser preview has separate storage. Deleting a conversation removes it from app storage. Storage failures are shown in the UI. Requests are restricted to HTTP on `127.0.0.1` or `localhost`; remote endpoints and credentials in URLs are rejected. The desktop content security policy also limits network connections to loopback. No analytics, accounts, remote fonts, or automatic model downloads are included. Model-generated images are not fetched, and model-generated links are displayed as text.

## Next milestones

- Managed Flare process lifecycle and model setup.
- Explicitly selected file context with source references.
- Export/import and stronger local persistence.
- Opt-in desktop tools with scoped permissions.
- Signed release builds and platform testing.

## License

MIT. See [LICENSE](LICENSE).
