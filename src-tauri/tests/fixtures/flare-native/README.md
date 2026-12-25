# flare-native test fixture

Copied unchanged from `apple/Tests/FlareKitTests/Fixtures/` in
[sauravpanda/flarellm](https://github.com/sauravpanda/flarellm) at `f619244`,
and identical at the revision `src-tauri/Cargo.toml` pins. `tiny.gguf` is a randomly
initialized two-layer Qwen3 (Q8_0, 128-token byte-level vocabulary) that
flarellm's own Rust API tests use; it produces deterministic but meaningless
text. `expected.json` is its greedy output for the prompt `ace`.

The Rust adapter tests in `src/native_tests.rs` load it; replace all three files
together when bumping the flarellm revision.
