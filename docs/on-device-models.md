# On-device models

Flare Desk can run a model inside the app, with no server. The [flarellm](https://github.com/sauravpanda/flarellm) engine is linked in as `flarellm-native`, pinned to an exact revision in [`src-tauri/Cargo.toml`](../src-tauri/Cargo.toml). This is the default on iOS. On desktop, choose **On this device** in Settings; the default there is a Flare server on the same computer.

A new desktop user may have no server. If the configured server doesn't answer, no model is chosen, there are no conversations and setup was never finished or skipped, the start screen offers two choices: run a model on this computer (the guided setup below) or connect to a Flare server (Settings). Nothing is downloaded and the server setting stays until the user picks a model and it loads. **Not now** keeps the server and doesn't ask again. The choices also go away if the server starts: while it is offline, the app checks again when its window gets focus or becomes visible, and about every 15 seconds while visible.

## Engine limits

The engine is a preview.

- **Models:** dense Qwen3 up to 1.7B parameters, with Q8_0, Q4_K_M, Q4_0 or F32 weights, plus a `tokenizer.json`.
- **Context:** 4,096 tokens on desktop and 1,024 on phones, shared by the instructions, the conversation and the reply. The app drops the oldest turns to fit, then shortens the reply limit from 512 (256 on phones) down to 64 tokens. The engine accepts up to 4,096 since [flarellm#579](https://github.com/sauravpanda/flarellm/pull/579).
- **Memory:** besides the weights, a full 4,096-token context took 1.3 GB for Qwen3 0.6B on an M1 Max, against 0.3 GB at 512 (flarellm's measurements). It grows with the conversation and is kept until the model is unloaded. Phones use less because this has not been measured on one.
- **Speed:** the engine reads the whole conversation again for every reply and every tool step, so the wait before the first word grows with the chat.
- **Compute:** CPU only. Phones use up to 4 threads; desktops use the engine's default thread pool.
- **Stopping:** stopping a reply stops the engine before its next token. While it is still reading the prompt, it stops within 256 tokens.
- **Folder tools:** the instructions take about 330 tokens with the default system prompt. The tools are offered only when those, one result and a short reply fit the context.

## Choosing a model

The first-run setup and Settings both list the catalog models with their size and tradeoff. The 1.1 GB model carries a stronger Wi-Fi note. In Settings you can switch between downloaded models, verify one, delete it, or download it again.

To use your own model, open **Use your own model file** in Settings and choose a GGUF file and its `tokenizer.json`. The app loads the pair right away to check it. Desktop uses the files where they are; iOS imports a copy into the app's data folder.

## Downloads

Downloads start only when you tap Download. They run in the Rust host rather than the page, whose content security policy allows only loopback connections. For each download, the host:

1. checks for free space: what is left to download plus 200 MiB;
2. streams each file to a partial file in the app's data folder;
3. resumes with HTTP Range requests after a dropped connection or a pause, and retries with backoff;
4. checks each file's size and SHA-256 against the catalog, then moves it into place.

On iOS, leaving the app pauses a download and returning resumes it. If iOS closes the app, the partial file can be resumed on the next launch. Cancelling deletes the partial files. Downloaded models are excluded from iCloud and device backups.

Only HTTPS is allowed, and redirects may go only to Hugging Face hosts.

## Damaged models

A model's files can be cut short or changed after they are installed. Each normal load checks only the file sizes, because hashing up to 1.1 GB on every launch would be slow. The full SHA-256 check runs in two cases:

- you tap **Verify** next to a downloaded model in Settings;
- a catalog model fails to load. If its files turn out to be intact, later failures in the same run of the app don't repeat the check.

The check runs in the background, shows its progress and can be stopped. It never runs alongside a download or removal of the same model. Stopping it, or a file that can't be read, doesn't mark the model as damaged.

If a file doesn't match the catalog, the model is marked as damaged and Flare won't load it, including after a restart. The files stay where they are until you choose **Download again**, which replaces only the files that failed the check, or **Delete**.

Model files you chose yourself have no known checksum. Flare never marks them as damaged or offers to replace them; it only shows the load error.

## Adding a catalog model

The catalog is data. Each entry in [`src-tauri/models.json`](../src-tauri/models.json) pins its file URLs to a commit, with sizes and hashes. [`src-tauri/src/models.rs`](../src-tauri/src/models.rs) validates the catalog and refuses entries the engine cannot run. Add a model there only once `flarellm` can run it.
