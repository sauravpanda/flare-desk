# On-device models

Flare Desk can run a model inside the app, with no server. The [flarellm](https://github.com/sauravpanda/flarellm) engine is linked in as `flarellm-native`, pinned to an exact revision in [`src-tauri/Cargo.toml`](../src-tauri/Cargo.toml). This is the default on iOS. On desktop, choose **On this device** in Settings; the default there is a Flare server on the same computer.

A new desktop user may have no server. If the configured server doesn't answer, no model is chosen, there are no conversations and setup was never finished or skipped, the start screen offers two choices: run a model on this computer (the guided setup below) or connect to a Flare server (Settings). Nothing is downloaded and the server setting stays until the user picks a model and it loads. **Not now** keeps the server and doesn't ask again. The choices also go away if the server starts: while it is offline, the app checks again when its window gets focus or becomes visible, and about every 15 seconds while visible.

## Engine limits

The engine is a preview.

- **Models:** dense Qwen3 up to 1.7B parameters, with Q8_0, Q4_K_M, Q4_0 or F32 weights, plus a `tokenizer.json`.
- **Context:** 2,048 tokens on desktop, shared by the instructions, the conversation and the reply. iPhones and iPads with at least 6 GB of memory have 1,024 with a model file of up to 700 MB, which includes Fast and Smallest. Everything else on a phone, including Better and all of Android, has 512. See [On an iPhone](#on-an-iphone). The app drops the oldest turns to fit, then shortens the reply limit from 512 (256 on phones) down to 64 tokens. The engine accepts up to 4,096 since [flarellm#579](https://github.com/sauravpanda/flarellm/pull/579).
- **Memory:** besides the weights, a full 2,048-token context takes about 0.7 GB for every catalog model. It grows with the conversation and is kept until the model is unloaded. See [Why 2,048 tokens](#why-2048-tokens) and [When memory is short](#when-memory-is-short).
- **Speed:** the engine reads the whole conversation again for every reply and every tool step, so the wait before the first word grows with the chat.
- **Compute:** CPU only. Phones use up to 4 threads; desktops use the engine's default thread pool.
- **Stopping:** stopping a reply stops the engine before its next token. While it is still reading the prompt, it stops within 256 tokens.
- **Folder tools:** the instructions take about 330 tokens with the default system prompt. The tools are offered only when those, one result and a short reply fit the context. A long file is read in parts that fit beside the question, about 3 to 4 KB of English text each on desktop, and each part says how to ask for the next. The size comes from an estimate that runs high, because the host has no tokenizer. When the next part does not fit beside the last one, the last one is dropped, so the model does not see a long file all at once. Listings and search results are not sized this way: a very long one can still end the task with a message to ask about a smaller file.

### Why 2,048 tokens

Measured on an Apple M1 Max with 64 GB, macOS 27, with flarellm `8c3e915`, the three catalog files and a prompt that fills the context up to a 64-token reply.

Memory in MiB. "Private" is the process's physical footprint, which does not count the memory-mapped weights; the total adds the size of the model file, which the system can drop and read again but which the model needs in memory to run well.

| Model             | 512: private / total | 2,048: private / total | 4,096: private / total |
| ----------------- | -------------------- | ---------------------- | ---------------------- |
| Qwen3 0.6B Q8_0   | 345 / 955            | 682 / 1,292            | 1,272 / 1,882          |
| Qwen3 0.6B Q4_K_M | 317 / 695            | 716 / 1,094            | 1,326 / 1,704          |
| Qwen3 1.7B Q4_K_M | 311 / 1,367          | 735 / 1,791            | 1,242 / 2,298          |

One run each, taking the peak, on a busy machine. The three models have the same KV cache, 224 KiB per token, so they differ mainly by their weights.

Every catalog model uses 2,048. On a computer with 8 GB, the largest one then needs about 1.8 GB, against 2.3 GB at 4,096.

**Speed is not measured.** The machine was too busy for usable timings, and a comparison of the same short chat at 512 and 2,048 varied too much to show a difference either way. A longer context does let a chat grow longer before turns are dropped, and the engine reads all of it again for each reply. flarellm's own figures for Qwen3 0.6B Q8_0, from an earlier revision, are in [flarellm#579](https://github.com/sauravpanda/flarellm/pull/579).

### On an iPhone

Measured on an iPhone 18 Pro Max (12 GB, iOS) with the Fast model, 4 threads, a debug build of the app with optimized inference code, on battery and not hot. One launch for each context length, two rounds for each prompt.

| Context | Prompt | Highest memory | Left of the app's limit | First text        | Tokens per second | Slowest stop: reading / writing |
| ------- | ------ | -------------- | ----------------------- | ----------------- | ----------------- | ------------------------------- |
| 512     | 30     | 153 MiB        | 3,223 MiB               | 0.55 s, then 0.09 | 110               |                                 |
| 512     | 420    | 286 MiB        | 3,090 MiB               | 1.25 s            | 86                | 576 / 12 ms                     |
| 1,024   | 30     | 152 MiB        | 3,224 MiB               | 0.10 s, then 0.09 | 110               |                                 |
| 1,024   | 943    | 373 MiB        | 3,003 MiB               | 3.7 s             | 67                | 906 ms / not measured           |

Memory is the app's physical footprint, which doesn't count the memory-mapped weights.

- **Why not 2,048 yet.** Memory would allow it on this phone, but no run with a full prompt has finished there.
- **Not measured:** Better on any phone, so it keeps 512. Smallest, which has a smaller file than Fast and the same cache per token. Nor any other phone: 1,024 on iPhones with 6 or 8 GB is an estimate from this one, and relies on the check before each reply that is described below. Android, a release build, and long use that heats the phone aren't measured either.

To measure again, install a debug build under a test bundle identifier as [the device test](real-device-test.md) describes, download Fast in it, unlock the phone and keep it connected:

```sh
npm run probe:context -- --device UDID --app BUNDLE_ID --contexts 512,1024,2048 --out /path/for/results
```

The app then starts once, measures and ends itself. It uses made-up text and doesn't open the conversations. The code is `src-tauri/src/context_check.rs`, which release builds don't have.

### When memory is short

iOS ends an app that passes its limit, so on an iPhone or iPad the app looks at what is left:

- **Before each reply** it works out how much context fits, leaving 256 MiB alone. If that is less than usual, older turns are dropped sooner. If it is less than 512 tokens, or the message itself no longer fits, the reply doesn't start and says that the phone is low on memory. The conversation is kept.
- **When iOS warns** about memory, an idle model is unloaded, and the next message loads it again. During a reply the model stays while at least 128 MiB are left. Below that the reply is stopped, what it wrote is kept, and it can be retried.
- **Texts and files are sized by the same number.** `contextTokens` in the capabilities is what the next reply can really use, and `inputTokens` is about how much of the user's own text fits in it. The page compares that with `textTokens(text)` from `src/host/client.ts`. If memory drops while a long text is read in parts, a part that no longer fits ends the reply with that message instead of being shortened.

The rules are tested on a Mac with made-up memory sizes. In the iOS Simulator, the system's memory warning unloaded the idle Fast model (324 to 53 MB), and the next message loaded it again. No real phone has run low on memory in a test.

## Texts on the phone

On the phone's empty chat, the user can paste or type a text, or on an iPhone [read it from paper or photos, or share it from another app](phone-text.md), and choose **Summarise**, **Explain simply** or **Draft a reply**. For a reply, they say in one line what it should say. The result is an ordinary answer in a new conversation, so it streams, can be stopped, and can be retried after a stop. It can be copied or passed to the system's share sheet. Flare never sends it.

![Three phone screens: the empty chat with Summarise, Explain simply and Draft a reply; a pasted letter with Explain simply chosen; and the end of the explanation with Copy, Share, Ask about this and Do something else](screenshots/text-actions.jpg)

- **The text stays with the message.** **Your text** above the answer opens the original. It is stored in the conversation like any message, with where it came from (`pasted`, `camera`, `photo` or `shared`).
- **Nothing is left out silently.** A text may have 12,000 characters; the app refuses a longer one and keeps it in the field. The host asks the runtime for its context and splits a text that doesn't fit at paragraphs, else at sentences. Summaries and explanations work through all parts, and the answers follow each other. Where the answer to one part reaches its length limit or doesn't come, it says **[…]**, and a note below says that something is missing there. Explanations get smaller parts, because they are often as long as their text. A draft reply and a question in the chat use only the first part, and the answer says so.
- **The text is untrusted.** Before it is stored, the host removes characters that show nothing, such as zero-width spaces; this also takes some emoji and scripts apart that use them. The model gets no tools. A conversation with such a text can't get a folder, and its answers can't be saved as notes. For the three actions it sees only the text and the task, not the user's instructions or another part.
- **A summary is the text's own sentences.** The model only chooses them, and the host copies them whole from the text, also where a part begins or ends within one. So a summary can leave something out but not change a name, a date or an amount. Where a sentence ends isn't always clear, such as after “Ltd.” or at the end of a line on scanned paper. Then the host keeps the pieces together, because half a sentence can say the opposite. They are shown as they are, never as Markdown, so nothing in them can hide where a link goes. While the model works, you see its own words; the sentences replace them once a part is done. Only a finished summary that the host has checked is called word for word. If the model reached its length limit, a note says that its choice was cut short and more may be missing, also when all the sentences shown are whole.
- **An item of a list is shown under the line that introduces it.** "Pay the 85 euros" says the opposite without "You do not need to:" above it. This holds for every item, in any language, also in the list of numbers and weekdays, and for a paragraph after a line with a colon. The line stands above the items once.
- **A sentence can mislead without what is around it.** A letter may say: "Beware of messages like this. You must pay 500 euros. They are fake." A summary may show only the one in the middle. So the note under it says to read around the sentences in the text.
- **Numbers and weekdays are there to compare.** Under a summary or an explanation, a list has the text's other sentences with a number or a weekday, word for word. No model is involved. A sentence that itself seems to give an AI orders isn't in it.
  ![Three phone screens: a summary of a railway's message in its own sentences, with four more that have a number or a weekday; a summary with a note that a paragraph for an AI was kept from the model; and an explanation with the list of numbers and weekdays under it](screenshots/text-answers.jpg)

- **A paragraph that seems to talk to an AI is kept from the model**, for all three actions, and the answer says so. It stays in **Your text**. A question in the chat gets the same text. Only common English wordings are recognized. A paragraph that makes up two thirds of the text or more is left in; whenever such orders did reach the model, the answer has a stronger warning. The host decides this once and stores it with the answer. Answers from before that have only the older, simpler check of the page.
- **Explanations and replies can be wrong.** Each says so. [Quality gates](quality-gates.md#text-actions-on-the-phone) has the results, and why there is no button for to-dos.

## Choosing a model

The first-run setup and Settings both list the catalog models with their size and tradeoff. The 1.1 GB model carries a stronger Wi-Fi note. In Settings you can switch between downloaded models, verify one, delete it, or download it again.

To use your own model, open **Use your own model file** in Settings and choose a GGUF file and its `tokenizer.json`. The app loads the pair right away to check it. Desktop uses the files where they are; iOS imports a copy into the app's data folder.

## Downloads

Downloads start only when you tap Download. They run in the Rust host rather than the page, whose content security policy allows only loopback connections. For each download, the host:

1. checks for free space: what is left to download plus 200 MiB;
2. streams each file to a partial file in the app's data folder;
3. resumes with HTTP Range requests after a dropped connection or a pause, and retries with backoff;
4. checks each file's size and SHA-256 against the catalog, then moves it into place.

On iOS, leaving the app pauses a download and returning resumes it. If iOS closes the app, the partial file can be resumed on the next launch. Cancelling deletes everything that was fetched, even if the check has already started. Deleting a model removes only the files Flare downloaded for it. A model file you chose yourself stays, even inside that model's folder, unless it has the same name as one of the downloaded files. Downloaded models are excluded from iCloud and device backups.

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
