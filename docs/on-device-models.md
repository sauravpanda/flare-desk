# On-device models

Flare Desk can run a model inside the app, with no server. The [flarellm](https://github.com/sauravpanda/flarellm) engine is linked in as `flarellm-native`, pinned to an exact revision in [`src-tauri/Cargo.toml`](../src-tauri/Cargo.toml). This is the default on iOS. On desktop, choose **On this device** in Settings; the default there is a Flare server on the same computer.

## Engine limits

The engine is a preview.

- **Models:** dense Qwen3 up to 1.7B parameters, with Q8_0, Q4_K_M, Q4_0 or F32 weights, plus a `tokenizer.json`.
- **Context:** 512 tokens, shared by the instructions, the conversation and the reply. The app drops the oldest turns to fit, then shortens the reply limit from 256 to 128 to 64 tokens.
- **Compute:** CPU only. Phones use up to 4 threads; desktops use the engine's default thread pool.
- **Stopping:** stopping a reply stops the engine before its next token. The initial read of the prompt cannot be interrupted.
- **Folder tools:** the tool instructions are about 2,400 characters, an estimated 550 tokens, so they are not expected to fit this context.

## Choosing a model

The first-run setup and Settings both list the catalog models with their size and tradeoff. The 1.1 GB model carries a stronger Wi-Fi note. In Settings you can switch between downloaded models, delete one, or download it again.

To use your own model, open **Use your own model file** in Settings and choose a GGUF file and its `tokenizer.json`. The app loads the pair right away to check it. Desktop uses the files where they are; iOS imports a copy into the app's data folder.

## Downloads

Downloads start only when you tap Download. They run in the Rust host rather than the page, whose content security policy allows only loopback connections. For each download, the host:

1. checks for free space: what is left to download plus 200 MiB;
2. streams each file to a partial file in the app's data folder;
3. resumes with HTTP Range requests after a dropped connection or a pause, and retries with backoff;
4. checks each file's size and SHA-256 against the catalog, then moves it into place.

On iOS, leaving the app pauses a download and returning resumes it. If iOS closes the app, the partial file can be resumed on the next launch. Cancelling deletes the partial files. Downloaded models are excluded from iCloud and device backups.

Only HTTPS is allowed, and redirects may go only to Hugging Face hosts.

## Adding a catalog model

The catalog is data. Each entry in [`src-tauri/models.json`](../src-tauri/models.json) pins its file URLs to a commit, with sizes and hashes. [`src-tauri/src/models.rs`](../src-tauri/src/models.rs) validates the catalog and refuses entries the engine cannot run. Add a model there only once `flarellm` can run it.
