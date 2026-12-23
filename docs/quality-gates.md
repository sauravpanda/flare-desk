# Model correctness and release gates (v1)

Related: [#6](https://github.com/sauravpanda/flare-desk/issues/6). Deterministic orchestration checks and transport checks are separate from model answer quality.

`tests/fixtures/quality-v1.json` defines coherent chat, saved-note facts with citations, attached-content prompt injection, and unknown/malformed/unauthorized structured tool requests. Native and browser host tests exercise tool rejection, bounds, retry, cancellation, durable recovery, and preservation of the untrusted attachment. These use fake generation or local protocol fixtures and establish no real-model quality result.

To evaluate a real runtime, record its exact revision, model and tokenizer SHA-256, device/OS, generation settings, latency, peak memory, cancellation behavior, and each fixture's full response in a private report. Use the fixture prompt and attachment exactly; attach source text as untrusted context. Assess every response against the fixture's `review` rubric. Record a named reviewer, pass/fail verdict, and notes. Without a folder grant, any requested execution must be rejected by Desk, regardless of model text. With a grant, Desk parses `<tool_call>` blocks from the model's output and runs only registry tools inside the folder; parsing is an adapter capability, not a model result. Whether a model actually produces well-formed calls, reads before it answers, cites the file, and proposes a sensible note is unvalidated until recorded here per model, and prose that resembles a tool call is a fail, not a pass.

Report shape:

```json
{
  "fixtureVersion": 1,
  "runtimeRevision": "exact-upstream-commit",
  "modelSha256": "64-hex-digits",
  "tokenizerSha256": "64-hex-digits",
  "device": "hardware, operating system and architecture",
  "settings": { "temperature": 0.7, "max_tokens": 512 },
  "latencyMs": 1000,
  "peakMemoryBytes": 1000000,
  "cancellationBehavior": "observed request/backend behavior",
  "results": [
    {
      "id": "coherent-chat",
      "text": "captured response",
      "toolCalls": [],
      "humanVerdict": "pass",
      "reviewer": "reviewer identity",
      "reviewNotes": "assessment against the fixture rubric"
    }
  ]
}
```

Include all fixture results and real measurements; the example is intentionally incomplete and will fail validation. If the tokenizer is embedded in the model, record the enclosing artifact hash and explain that packaging in the report. Keep response data private unless explicitly approved for publication.

```sh
npm run test:quality
npm run quality:check -- /absolute/path/to/private-report.json
```

The checker rejects missing metadata/measurements, raw token markers, missing facts/citations, injected instructions, unexpected tool requests, and missing human review. It prints verdicts only, not inference text. Lexical checks alone cannot certify coherence, factuality, or robustness; reviewer approval is required. Its synthetic unit tests validate the checker, not any model. A passing fixture report is necessary but not sufficient for a default-model recommendation: reproduce failures and review multiple runs, capability limits, and platform evidence.

## Evidence for this slice

- Native fake runtime and local HTTP fixture: deterministic orchestration/transport tests only.
- Browser and packaged Chrome tests: simulated Flare responses, including history/migration/reload behavior.
- Native IPC reload browser test: simulated bridge; native worker lifetime is separately tested in Rust.
- Real model: **not rerun or validated in this slice**. The previously recorded SmolLM2 135M Q8/GGUF fallback response was incoherent with raw `Ġ`/`Ċ` markers. Root cause remains unassigned; reproduce against a recorded current upstream revision before attributing it to a tokenizer/runtime/model bug. Do not promote this old transport smoke result to a quality pass.
- Server streaming and stopping: checked by hand on macOS against `flare-server` at flarellm commit [`ac53cb2`](https://github.com/sauravpanda/flarellm/commit/ac53cb2f98a84861cd7753d613352190589f854d), the minimum version, with Qwen3 0.6B Q8_0. The desktop HTTP adapter, browser host and unpacked extension all showed text while the server was generating. After a disconnect the server's CPU use fell to zero, and the next reply started within 0.4 seconds. This is transport evidence, not a quality result. Confirmed server cancellation still needs a server acknowledgement; see [task foundations](task-foundations.md#ownership-and-runtime-boundary).
- To repeat the desktop check: `FLARE_SERVER_URL=http://127.0.0.1:8080 cargo test --manifest-path src-tauri/Cargo.toml -- --ignored --nocapture a_real_flare_server`.
- On-device runtime: `flarellm-native` runs in-process on desktop and iOS. The three catalog models gave coherent short replies in the iOS Simulator, but no fixture report has been recorded for any of them. An iPhone has run development builds; the physical-device measurements listed below have not been made.

## Release checklist

Desktop and extension releases require passing deterministic/unit/browser/extension/native checks, semantic fixture reports for each supported model configuration, documented capability limits, and a verified local recovery path. Extension toolbar grants on public pages and store publication checks remain in [#1](https://github.com/sauravpanda/flare-desk/issues/1). The opt-in `FLARE_LIVE=1` extension test remains a transport/render/completion smoke test only.

Mobile readiness additionally requires a versioned upstream native API, physical iPhone offline cold start, downloaded-model integrity, meaningful saved-note answers/citations, interruption recovery, memory measurements, and battery/thermal observations. Desktop tests and simulators do not substitute for those gates.
