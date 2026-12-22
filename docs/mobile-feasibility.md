# Mobile feasibility spike: flarellm on iOS / Android

Date: 2026-12-15 · Base: `edd6421` (main) · Host: Apple Silicon, Xcode 27.1, stable Rust
Goal: can Flare Desk (Tauri 2) embed the engine in-process on phones (Option B)?

**Short answer: yes, it compiles for every mobile target with no code changes.**
The repo already ships a mobile-oriented crate (`flare-native`) and a Swift package
(`apple/`, FlareKit) from #544. What's left is about the API surface, memory use,
and Android tooling. The build itself is not a blocker.

## 1. Workspace survey

| Crate                          | Role                                                     | Mobile-relevant notes                                                                                                                                                                                                                                                                                    |
| ------------------------------ | -------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `flare-core` (`flarellm-core`) | Model, KV cache, sampling, BPE tokenizer, chat templates | Pure Rust (regex, serde, unicode-normalization, rayon). NEON kernels under `cfg(target_arch="aarch64")`. On iOS/Android aarch64, `matvec` uses the NEON path; Accelerate `cblas_sgemv` is only used on `target_os="macos"`. `build.rs` links `Accelerate.framework` on macOS/iOS/tvOS (harmless on iOS). |
| `flare-loader`                 | GGUF/SafeTensors parse + dequant                         | Pure Rust, reads through `Read + Seek` (`BufReader<File>`). **No mmap**, so weights are copied into heap `Vec`s.                                                                                                                                                                                         |
| `flare-native`                 | Serial C ABI over core+loader (`staticlib` + `rlib`)     | Used by FlareKit. Restricted to dense Qwen3 ≤0.6B, Q8_0/F32, context 32–512, greedy decoding.                                                                                                                                                                                                            |
| `flare-gpu`                    | wgpu 24 compute + WGSL                                   | Backends: Metal (Apple), Vulkan (Android), WebGPU. The Qwen3 GPU path is not implemented (see `apple/README.md`).                                                                                                                                                                                        |
| `flare-simd`                   | WASM SIMD128 fallback                                    | Not needed on mobile.                                                                                                                                                                                                                                                                                    |
| `flare-web`                    | wasm-bindgen browser glue                                | Not needed on mobile.                                                                                                                                                                                                                                                                                    |
| `flare-server`                 | axum/tokio OpenAI-compatible server (`tokio` "full")     | Desktop only; don't ship it to phones.                                                                                                                                                                                                                                                                   |
| `flare-edge`, `flarellm`       | Edge-runtime wrapper and facade crate                    | Not needed.                                                                                                                                                                                                                                                                                              |

- No C/C++ dependencies, no `cc`/`bindgen`. The only `build.rs` is the
  Accelerate link line above.
- Desktop-only patterns: `flare-server` (tokio full, sockets). Core uses
  `std::thread::available_parallelism` and a global rayon pool capped at 10
  threads, which works on mobile but should be capped lower (`RAYON_NUM_THREADS`
  or a builder call) to avoid thermal throttling on 6–8-core phones.
- Core and loader don't hard-code any file paths. The caller supplies the model and
  tokenizer paths.

## 2. Build results

Command: `cargo build --release -p <crate> --target <triple>`, with
`IPHONEOS_DEPLOYMENT_TARGET=18.0`.

| Target                  | core + loader + native            | flare-gpu (wgpu/Metal/Vulkan) | Notes                                                                                                                                                                                                                  |
| ----------------------- | --------------------------------- | ----------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `aarch64-apple-ios`     | **PASS** (22 s)                   | **PASS** (40 s)               | `libflare_native.a` is 29 MB (fat LTO, unstripped).                                                                                                                                                                    |
| `aarch64-apple-ios-sim` | **PASS** (18 s)                   | **PASS** (42 s)               |                                                                                                                                                                                                                        |
| `aarch64-linux-android` | **PASS** (27 s, rlib + staticlib) | **PASS** (`cargo check`)      | **No NDK installed** (`$ANDROID_NDK_HOME` unset, no `~/Library/Android/sdk`). Rlibs and `.a` don't need a linker, so they build. Linking the final `.so` that Tauri's Android app loads needs the NDK clang toolchain. |

No compiler errors, and no cfg or feature changes were needed. This spike made no
source changes; only this report was added.

`apple/scripts/build.sh` already produces `FlareNative.xcframework` (iOS device,
iOS simulator and macOS slices), and `swift test --package-path apple` runs it.

## 3. Blockers and proposed fixes

| #   | Blocker                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           | Severity                                    | Smallest fix                                                                                                                                                                                                                                                                                                                                                                                                                        |
| --- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| B1  | **No public Rust API on `flare-native`.** `NativeEngine`'s `load`, `begin`, `prefill`, `next` and `reset` are private. The only public surface is the JSON-over-C ABI, which is awkward to call from Rust inside Tauri.                                                                                                                                                                                                                                                                                                           | Must fix                                    | Make those methods `pub` and return typed structs (`Begin{prompt_tokens}`, `Step{text, finish_reason, …}`) instead of `serde_json::Value`. The C functions stay as thin wrappers. About 100 lines, no behaviour change.                                                                                                                                                                                                             |
| B2  | **Model coverage.** `flare-native::load` rejects anything except dense Qwen3 ≤0.6B, Q8_0/F32, context ≤512. Flare Desk wants 0.5–3B Q4.                                                                                                                                                                                                                                                                                                                                                                                           | Must fix for the product, not for the build | Relax the gate step by step. Core already has Q4_0/Q4_K dequant and `matvec_q4k_*` kernels, and supports the Llama, Qwen2 and Qwen3 architectures. Each newly allowed (architecture, quant, size) combination needs a correctness test and a memory audit, as the code comment says.                                                                                                                                                |
| B3  | **Memory footprint.** There's no mmap, and embeddings and output stay in expanded f32. Qwen3-0.6B Q8 (a 651 MB download) measured **1.85–1.89 GB peak RSS** on Mac (`apple/README.md`, including XCTest overhead). That's about 2.9× the file size. Extrapolating, a 1.5B Q4 (~1 GB file) would need roughly 2.5–3 GB, and a 3B Q4 (~2 GB file) roughly 5–6 GB. iOS kills foreground apps at about 3 GB on 6 GB phones and about 5 GB on 8 GB phones (Increased Memory Limit entitlement helps). Many Android phones are similar. | **Main risk**                               | (a) Keep the token-embedding and output matrices quantized (dequantize per row on lookup, quantized matvec for the logits). The vocab × hidden f32 copy is about 0.6 GB for Qwen3 (151936 × 1024 × 4 B), and more if output isn't tied. (b) Optional mmap of the GGUF on native (`memmap2`, `cfg(not(wasm32))`) so pages are clean and evictable. (c) Use a Q8 or ring KV cache with a bounded context. Target ≤1.3× the file size. |
| B4  | **Android NDK missing** on this machine.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          | Tooling                                     | Install Android Studio → SDK Manager → NDK (r26+), then set `ANDROID_NDK_HOME`. `tauri android init` needs it anyway. Not installed here, as instructed.                                                                                                                                                                                                                                                                            |
| B5  | **No GPU path for current models.** The CPU NEON path is the only tested route. wgpu compiles for Metal/Vulkan, but the Qwen3 kernels aren't implemented or validated.                                                                                                                                                                                                                                                                                                                                                            | Fine for v1                                 | Ship CPU/NEON for 0.5–1.5B. Treat Metal (and Vulkan) as a later performance phase. wgpu on iOS uses Metal, so no new GPU dependency is needed.                                                                                                                                                                                                                                                                                      |
| B6  | Greedy decoding only in `flare-native`. Prefill runs as one uninterruptible batch.                                                                                                                                                                                                                                                                                                                                                                                                                                                | Minor                                       | Core has `sampling.rs` (temperature/top-p). Wire it into `begin`. Chunked prefill would make cancellation faster.                                                                                                                                                                                                                                                                                                                   |
| B7  | Thread pool capped at 10 threads                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  | Minor                                       | Cap it at the performance-core count (2 on iPhone, about 4 on Android) to limit heat. Benchmark this on a real device.                                                                                                                                                                                                                                                                                                              |

## 4. In-process API for Flare Desk's runtime adapter

Flare Desk's `Runtime` trait (`src-tauri/src/runtime.rs`) is
`generate(settings, messages, events: Sender<GenerationEvent>) -> RuntimeFuture`.
An `EmbeddedRuntime` can depend directly on `flarellm-native` as an rlib, with no
C ABI or HTTP. With B1 fixed, the adapter calls:

```rust
// once, off the UI thread (spawn_blocking); keep it in Arc<Mutex<NativeEngine>>
let engine = NativeEngine::load(model_path, tokenizer_path, context)?;   // GGUF + tokenizer.json from app data dir

// per request (inside tokio::task::spawn_blocking)
engine.begin(Request { messages: Some(msgs), prompt: None, max_tokens })?; // applies Qwen3 chat template
engine.prefill()?;                                                         // whole prompt, one batch
loop {
    let step = engine.next()?;            // one token; UTF-8-safe text chunk
    events.blocking_send(GenerationEvent::Text(step.text))?;  // backpressure; Err => client gone
    if step.finish_reason.is_some() || cancelled.load(Relaxed) { break }
}
engine.reset()?;                          // on cancel; keeps weights loaded
```

- **Load from an arbitrary path:** yes. `File::open` + `BufReader` on any path,
  for example Tauri's `app_data_dir()`.
- **Streaming without HTTP:** yes. Each `next()` call produces one token, so it
  works as a pull iterator. Cancellation is cooperative between tokens.
- **Send/Sync:** `ComputeBackend: Send + Sync`, and the engine has no `Rc`/`RefCell`,
  so it can live behind `Arc<Mutex<_>>` and run in `spawn_blocking`. Calls must be
  serial, as `flare-native` documents.
- **Tokenizer:** use the upstream `tokenizer.json`, not the GGUF-embedded vocab
  (see §6).
- A lower-level option is to use `flare_core::model::Model` +
  `flare_loader::weights::load_model_weights_with_raw_opt` directly. That is the
  same ~60 lines as `NativeEngine::load` and gives full control over sampling, but
  duplicates the safety gates. Prefer B1.

## 5. Metal on iOS

The wgpu Metal backend compiles for `aarch64-apple-ios` and `-sim`, so the
toolchain supports it. No inference kernels are wired up or validated for the
supported model family, and `apple/README.md` says "Qwen3 Metal is not
implemented". On the CPU side, iOS uses the hand-written NEON kernels, including
the Q8 × f32 NEON optimizations from #545. Accelerate's `cblas_sgemv` is used only
on macOS, so it isn't involved here. Expect usable decode speed for 0.5–1B on the
A17/M-class CPUs and slower speed at 3B. Measure on a device before promising
numbers.

## 6. Side finding: the SmolLM2 `Ġ`/`Ċ` output bug

**Likely cause:** `flare_loader::tokenizer::GgufVocab`, the fallback the server uses
when no `tokenizer.json` is given (`flare-server/src/main.rs:172-180`), only
implements **SentencePiece** conventions:

- `decode` handles `▁` and `<0xNN>`, but not the GPT-2 byte-level mapping. So
  `Ġ` (space) and `Ċ` (newline) come out literally.
- `encode` inserts `▁` and merges by score. SmolLM2 (and Qwen) GGUFs use
  `tokenizer.ggml.model = "gpt2"`, a byte-level BPE with merges, so prompts are
  tokenized wrongly and the output is incoherent.

**Fix options:**

1. Workaround: always pass the model's `tokenizer.json`.
2. Proper fix: in `GgufVocab`, branch on `tokenizer.ggml.model`. For `"gpt2"`,
   build `flare_core::tokenizer::BpeTokenizer` from `tokenizer.ggml.tokens` and
   `tokenizer.ggml.merges`. That tokenizer already has byte-level decode
   (`decode_bytes`).

Not fixed in this spike.

## 7. Recommendation

**GO for iOS-first, CPU-only, ≤1.5B models. Android follows once the NDK is set up.**

| Phase | Work                                                                                                                                                                                      | Estimate  |
| ----- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------- |
| 1     | B1: public Rust API on `flare-native` (typed structs) + Flare Desk `EmbeddedRuntime` behind a `cfg(mobile)` feature; `tauri ios init`; Qwen3-0.6B Q8 running on a simulator and an iPhone | 3–5 days  |
| 2     | B3 memory work: quantized embedding/output + mmap; measure RSS on a real iPhone                                                                                                           | 4–7 days  |
| 3     | B2: allow Qwen2.5/Qwen3 1.5B and Llama-3.2-1B at Q4_K_M, with parity tests; sampling (B6); thread cap (B7)                                                                                | 4–6 days  |
| 4     | Android: NDK, `tauri android init`, the same adapter, plus Vulkan/RAM checks on a mid-range device                                                                                        | 3–5 days  |
| 5     | (Later) Metal and Vulkan kernels for decode; 3B models                                                                                                                                    | 2–4 weeks |

Total for a usable iOS + Android build with 0.6–1.5B models: **about 3–4 engineer
weeks**. 3B Q4 on phones is **no-go until B3 lands**. At the current ~3× RSS ratio
it would exceed iOS app memory limits on most devices.

## 8. Android toolchain and build (2026-12-22, Flare Desk)

Follow-up on B4, in the Flare Desk repo. Android Studio is not installed on
this machine and was not needed; the command-line tools were enough.

| Step     | What was done                                                                                                                                                                                                                                                                                                                                                                                                               | Result                                                                                                                                                          |
| -------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| SDK      | `arch -arm64 brew install --cask android-commandlinetools` (the shell runs under Rosetta, so plain `brew` refuses casks). SDK root `/opt/homebrew/share/android-commandlinetools`. `sdkmanager --licenses`, then `platform-tools`, `platforms;android-35`, `platforms;android-36`, `platforms;android-37.0`, `build-tools;35/36/37.0.0`, `ndk;27.2.12479018`, `emulator`, `system-images;android-35;google_apis;arm64-v8a`. | OK, about 6 GB. The project `tauri android init` generates targets `compileSdk`/`targetSdk` 37 (AGP 9.3.1, Gradle 9.6.1); the Tauri Android library targets 36. |
| JDK      | Gradle 9 / AGP 9 need JDK 17+. The Homebrew `openjdk` on the machine is 24; `temurin@17` (cask) needs `sudo`, so `brew install openjdk@17` (formula, no sudo). `JAVA_HOME=/opt/homebrew/opt/openjdk@17/libexec/openjdk.jdk/Contents/Home`.                                                                                                                                                                                  | OK                                                                                                                                                              |
| Rust     | `aarch64-linux-android` was already installed; `tauri android init` added `armv7`, `i686`, `x86_64` Android targets.                                                                                                                                                                                                                                                                                                        | OK                                                                                                                                                              |
| Project  | `npm run tauri android init` with `ANDROID_HOME`, `NDK_HOME`, `JAVA_HOME` set → `src-tauri/gen/android` (tracked, like `gen/apple`).                                                                                                                                                                                                                                                                                        | OK                                                                                                                                                              |
| Emulator | `avdmanager create avd -n flare_api35 -k "system-images;android-35;google_apis;arm64-v8a" -d pixel_7`, started with `emulator -avd flare_api35 -memory 4096`.                                                                                                                                                                                                                                                               | OK                                                                                                                                                              |
| Build    | `npm run tauri android build -- --debug --target aarch64 --apk`.                                                                                                                                                                                                                                                                                                                                                            | See `docs/phone-control.md` for the demo it enables.                                                                                                            |

Environment to export before any `tauri android` command:

```sh
export ANDROID_HOME=/opt/homebrew/share/android-commandlinetools
export NDK_HOME=$ANDROID_HOME/ndk/27.2.12479018
export JAVA_HOME=/opt/homebrew/opt/openjdk@17/libexec/openjdk.jdk/Contents/Home
export PATH=$ANDROID_HOME/platform-tools:$ANDROID_HOME/emulator:$PATH
```
