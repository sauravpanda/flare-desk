# Task foundations, first slice

Implements part of [#4](https://github.com/sauravpanda/flare-desk/issues/4) and [#5](https://github.com/sauravpanda/flare-desk/issues/5), following [roadmap #3](https://github.com/sauravpanda/flare-desk/issues/3). Neither issue is complete.

## Ownership and runtime boundary

`src-tauri/src/{contract,runtime,host,store}.rs` is the desktop host. React subscribes through `src/host/client.ts`; Tauri commands submit, inspect, cancel, save settings, and delete conversations. Workers are owned by an `Arc<Host>` and the native executor, not an IPC response, React effect, or webview. Reloading a desktop webview reattaches to persisted state without cancelling inference. Closing a window during work minimizes it so the native host stays alive and the window remains reachable. On iOS there is no such window: when the app resigns active, the host interrupts the executing task (cancellation intent commits first, partial output is kept, retry is explicit), and a process killed in the background is recovered as interrupted on the next launch. Background execution time for in-process inference is a follow-up. Explicit application Quit or process termination interrupts the host; restart recovers durable state, without automatic replay. A native startup/storage failure remains visible in the UI.

`Runtime` v1 advertises provider identity, incremental delivery, cancellation support, context tokens (null means unknown), and tool support. It receives a frozen settings/messages request and emits bounded text/tool-request events. Completion/error is the generation future's result. Fake and Flare HTTP providers run through the same host. Fake cancellation is confirmed because dropping its future ends its work. A future native iOS adapter must implement this boundary after Flare publishes a versioned API; no Swift/native inference code is duplicated here. Cancellation capability may be advertised as confirmed only when ending the generation future actually ends inference. A structured cross-provider error taxonomy and runtime API negotiation beyond v1 remain follow-ups.

Flare owns model downloads, caching, verification, tokenization, inference, and performance. Desk owns task state, permissions, persistence, and UI. The HTTP adapter sends the existing Flare SSE request, restricts requests to loopback, disables redirects and proxy routing in the native client, and rejects truncated/malformed responses. Incremental generation and context capacity are **not** inferred from SSE framing or model discovery. Closing the HTTP request does not confirm backend cancellation; this depends on [flarellm#519](https://github.com/sauravpanda/flarellm/issues/519).

The browser/Chrome implementation uses the same TypeScript wire shapes with a separate `BrowserHost` and HTTP adapter. Its module-owned service survives React unmount/remount. A Chrome panel/document unload ends its request; durable recovery marks it interrupted. It does not pretend a Manifest V3 worker can guarantee continuous inference. Native file locks and browser Web Locks exclude a second owner before crash recovery. A second panel displays an actionable error instead of recovering the first panel's live work. This is local ownership, not device pairing or synchronization.

## Bounds and transitions

One executing task per host; one model step per task; zero authorized tool calls. Input is capped at 256 KiB (serialized submission), generated UTF-8 text at 64 KiB, an SSE frame at 256 KiB, and elapsed generation at 180 seconds. Native provider delivery has an eight-event channel. Limits are enforced by the host, not React. Provider context tokens remain unknown for HTTP: the input byte cap is a safety bound, not a context-window guarantee.

| Current state                                | Allowed next states                                              |
| -------------------------------------------- | ---------------------------------------------------------------- |
| queued                                       | running, cancelling, interrupted                                 |
| running                                      | completed, failed, cancelling, interrupted, waiting-for-approval |
| cancelling                                   | cancelled, interrupted                                           |
| waiting-for-approval                         | cancelled (reserved for future review UI)                        |
| completed / failed / interrupted / cancelled | none                                                             |

Retry creates a new stable task/step ID, links `retryOf`, and preserves the original user history without duplicating its message. A chain is limited to three attempts and each predecessor can have only one retry child. An identical submission key returns the existing task without a second worker. Retrying never moves an old terminal task back to running. The current conversation displays the newest attempt; historical attempt metadata/events remain, but a dedicated previous-output artifact viewer is deferred.

Cancellation intent commits before the worker receives it. Cancellation wins over late output/completion. `cancelled` is reserved for confirmed provider cancellation. HTTP stop becomes `interrupted`, with `client-disconnected-backend-unconfirmed` displayed in the UI. Deadline/output limits terminate client work with truthful status. Storage failure stops execution, keeps the last committed data, and blocks further work until repaired/reopened.

Tools are disabled. Unknown tools and malformed argument objects fail before any execution; attachments are serialized as untrusted source material, never authorization. The schema reserves approval records and external-action steps, but no tool executor, approval grant flow, or arbitrary shell access is implemented. Multi-step planning and selected-folder tools belong to the next slice.

## Persistence and migration

Native data lives in the application's data directory, in `desk-v1.sqlite3` (SQLite WAL, synchronous FULL). Schema version 1 includes metadata/device identity, conversations, tasks, steps, approvals, ordered events, and deletion tombstones. A task/assistant checkpoint and its event commit in one transaction. Event IDs are `<task-id>:<sequence>` with a unique per-task sequence constraint. Prompts and attachments are stored as application data, not diagnostic logs. No credential fields or device tokens are introduced; future secrets belong in platform credential storage. Data is not encrypted at rest.

`flare-desk:v1` history is imported once. IDs, messages, inline attachments, and interrupted flags are preserved. Validation occurs before mutation; corrupt input is reported, not silently filtered into empty history. The exact source and migration marker commit with imported conversations. Import is safe to rerun, skips already-present IDs, and respects deletion tombstones. Existing native history is authoritative. Browser/Chrome uses one atomic `localStorage.setItem` for the versioned host document (`flare-desk:host:v1`), including a legacy backup and migration result; it retains its own device ID and history.

Before any deletion, rollback can use the untouched original `flare-desk:v1` copy, or the exact backup in native metadata/browser host data. To roll back the application version, close Desk and back up the entire data directory (including any WAL files) first. Do not delete a live database or copy open database files to a peer. If migration fails, fix/recover the source and reopen; do not remove the source to suppress the error. The app never automatically downgrades a future schema.

Recovery marks queued/running/cancelling tasks interrupted and preserves partial assistant text. Retry is explicit. If an external-action intent is pending without a recorded result, recovery marks `waiting-for-approval` with `needsReview=true`. Such tasks cannot be retried or deleted through current APIs. Review resolution and action execution are deferred, so this quarantine intentionally has no automatic escape. Exactly-once execution for arbitrary external actions is not claimed.

Deletion removes the conversation and inline attachments, associated tasks/steps/approvals/events, and legacy backup copies. It records a tombstone for future synchronization. Because an exact legacy backup may contain the deleted attachment, the entire legacy backup and original localStorage source are removed on explicit deletion; rollback through that copy then ends. Active/review-required conversations cannot be deleted. Filesystem snapshots and OS backups are outside this deletion operation.

Export/import UI is deferred. A future portable export must include a schema version, conversations and inline attachments, task/event/approval records, owner IDs and tombstones; it must exclude credentials. Import must validate before an atomic commit, deduplicate IDs/events, honor tombstones, and preserve ownership. Imported active tasks must be interrupted or require review, never automatically execute or transfer ownership. A raw SQLite file is a local recovery backup, not a synchronization/export protocol.

## Acceptance coverage and remaining work

Implemented: shared typed v1 contracts; fake/HTTP providers; bounded state machine; host-owned native execution; stable task/step/device IDs; visible progress and honest cancellation; SQLite checkpoints and ordered deduplicated events; idempotent backed-up migration; explicit restart recovery; uncertain-action quarantine; browser/Chrome compatibility; deterministic failure-path tests. Storage tests inject read-only/quota failures; restart tests reopen databases at deliberately persisted crash boundaries. The native bridge browser test simulates IPC, while Rust tests exercise the real native worker and SQLite repository.

Remaining: multi-step agent/tool execution, approval UX and durable approved-action workflow, pause/resume beyond explicit generation retry, structured error taxonomy, portable export/import UI, event/artifact retention management, credential integration when needed, peer synchronization/device authentication, on-device (in-process) runtime adapter, mobile background execution, Android, physical-device tests, and real-model semantic validation. The current UI polls snapshots; a later event subscription can use the persisted sequence numbers. No default model is recommended by this PR.

See [quality gates](quality-gates.md) for reproducible checks and validation limits.
