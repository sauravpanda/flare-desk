import { describe, expect, it } from "vitest";
import {
  enoughSpace,
  entryStatus,
  formatBytes,
  formatEta,
  fraction,
  isActiveModel,
  isLargeDownload,
  modelBytes,
  networkHint,
  type ModelEntry,
} from "./models";
import { defaults } from "./types";

const entry = (over: Partial<ModelEntry> = {}): ModelEntry => ({
  id: "qwen3-0.6b-q8_0",
  name: "Qwen3 0.6B",
  summary: "Quick everyday chat",
  goodFor: ["Short answers"],
  recommended: true,
  engine: { architecture: "qwen3", parameters: 6e8, quantization: "Q8_0" },
  model: {
    file: "m.gguf",
    url: "https://huggingface.co/m",
    bytes: 639_446_688,
    sha256: "a".repeat(64),
  },
  tokenizer: {
    file: "tokenizer.json",
    url: "https://huggingface.co/t",
    bytes: 11_422_654,
    sha256: "b".repeat(64),
  },
  installed: null,
  download: null,
  ...over,
});
const progress = (state: NonNullable<ModelEntry["download"]>["state"]) => ({
  id: "qwen3-0.6b-q8_0",
  state,
  received: 10,
  total: 100,
  bytesPerSec: 1,
  message: null,
});

describe("model download helpers", () => {
  it("formats sizes the way the OS reports storage", () => {
    expect(formatBytes(modelBytes(entry()))).toBe("651 MB");
    expect(formatBytes(48e9)).toBe("48.0 GB");
  });
  it("estimates the time left", () => {
    expect(formatEta(100, 0)).toBe("");
    expect(formatEta(0, 10)).toBe("");
    expect(formatEta(30e6, 1e6)).toBe("Less than a minute left");
    expect(formatEta(600e6, 5e6)).toBe("About 2 min left");
    expect(formatEta(4_000e6, 1e6)).toBe("About 1 h 7 min left");
  });
  it("warns harder about Wi-Fi for downloads of a gigabyte or more", () => {
    const small = entry();
    const big = entry({
      model: { ...entry().model, bytes: 1_107_409_472 },
    });
    expect(isLargeDownload(small)).toBe(false);
    expect(isLargeDownload(big)).toBe(true);
    expect(networkHint(small)).toMatch(/if your data plan is limited/);
    expect(networkHint(big)).toBe(
      "1.1 GB is a big download. Use Wi-Fi: on mobile data it can take a long time and use much of your plan.",
    );
  });
  it("clamps the progress fraction", () => {
    expect(fraction({ received: 50, total: 200 })).toBe(0.25);
    expect(fraction({ received: 300, total: 200 })).toBe(1);
    expect(fraction({ received: 5, total: 0 })).toBe(0);
  });
  it("derives a row's status from install and download state", () => {
    expect(entryStatus(entry())).toBe("available");
    expect(entryStatus(entry({ download: progress("cancelled") }))).toBe(
      "available",
    );
    expect(entryStatus(entry({ download: progress("paused") }))).toBe("paused");
    expect(entryStatus(entry({ download: progress("failed") }))).toBe("failed");
    expect(
      entryStatus(
        entry({
          installed: { model: "/m", tokenizer: "/t" },
          download: progress("failed"),
        }),
      ),
    ).toBe("installed");
  });
  it("puts running work first, then damage, before anything else", () => {
    const paths = { model: "/m", tokenizer: "/t" };
    const damaged = entry({ damaged: { message: "Damaged.", paths } });
    expect(entryStatus(damaged)).toBe("damaged");
    expect(entryStatus({ ...damaged, download: progress("checking") })).toBe(
      "checking",
    );
    expect(entryStatus({ ...damaged, download: progress("downloading") })).toBe(
      "downloading",
    );
    expect(
      entryStatus(entry({ installed: paths, download: progress("cancelled") })),
    ).toBe("installed");
    // Still the chosen model, so deleting it clears the choice.
    expect(
      isActiveModel(damaged, {
        ...defaults,
        runtime: "native",
        modelPath: "/m",
      }),
    ).toBe(true);
  });
  it("checks free space, without blocking when it is unknown", () => {
    expect(enoughSpace(entry(), { models: [], freeBytes: 2e9 })).toBe(true);
    expect(enoughSpace(entry(), { models: [], freeBytes: 300e6 })).toBe(false);
    expect(enoughSpace(entry(), { models: [], freeBytes: null })).toBe(true);
  });
  it("knows which installed model is in use", () => {
    const installed = entry({ installed: { model: "/m", tokenizer: "/t" } });
    expect(
      isActiveModel(installed, {
        ...defaults,
        runtime: "native",
        modelPath: "/m",
      }),
    ).toBe(true);
    expect(
      isActiveModel(installed, {
        ...defaults,
        runtime: "http",
        modelPath: "/m",
      }),
    ).toBe(false);
    expect(
      isActiveModel(entry(), {
        ...defaults,
        runtime: "native",
        modelPath: "/m",
      }),
    ).toBe(false);
  });
});
