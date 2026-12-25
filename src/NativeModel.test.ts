import { describe, expect, it } from "vitest";
import { describeModel, fileName, nativeLimits } from "./NativeModel";

describe("on-device model settings", () => {
  it("shows the picked file's name on any platform", () => {
    expect(fileName("/Users/me/models/qwen3-0.6b-q8_0.gguf")).toBe(
      "qwen3-0.6b-q8_0.gguf",
    );
    expect(fileName("C:\\models\\tokenizer.json")).toBe("tokenizer.json");
    expect(fileName(null)).toBe("");
  });
  it("summarizes a loaded model", () => {
    expect(
      describeModel({
        name: "qwen3-0.6b-q8_0",
        bytes: 639_447_744,
        contextTokens: 2048,
        threads: 4,
      }),
    ).toBe(
      "Ready: qwen3-0.6b-q8_0 · 639.4 MB · 2048-token context · 4 threads",
    );
    expect(
      describeModel({
        name: "tiny",
        bytes: 1,
        contextTokens: 2048,
        threads: null,
      }),
    ).toBe("Ready: tiny · 0.1 MB · 2048-token context");
  });
  it("states the engine's limits", () => {
    expect(nativeLimits).toMatch(
      /Qwen3.*1\.7B.*Q8_0, Q4_K_M, Q4_0 or F32.*2,048 tokens/,
    );
  });
});
