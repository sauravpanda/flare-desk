import { describe, expect, it, vi, afterEach } from "vitest";
import { chat, consumeStream, getModels, normalizeEndpoint } from "./api";
import { defaults } from "./types";
import { restore } from "./storage";
const encoder = new TextEncoder();
function stream(text: string, fragment = false) {
  const bytes = encoder.encode(text);
  return new ReadableStream<Uint8Array>({
    start(controller) {
      if (fragment)
        bytes.forEach((byte) => controller.enqueue(new Uint8Array([byte])));
      else controller.enqueue(bytes);
      controller.close();
    },
  });
}
afterEach(() => vi.unstubAllGlobals());
describe("local endpoint boundary", () => {
  it("normalizes local server URLs", () => {
    expect(normalizeEndpoint("http://localhost:8080/v1/")).toBe(
      "http://localhost:8080",
    );
    expect(normalizeEndpoint(" http://127.0.0.1:8080 ")).toBe(
      defaults.endpoint,
    );
  });
  it.each([
    "https://example.com",
    "http://127.0.0.1.evil.com",
    "http://user:password@localhost",
    "http://localhost/private",
    "http://localhost?token=x",
    "file:///tmp/model",
  ])("rejects %s", (url) => {
    expect(() => normalizeEndpoint(url)).toThrow();
  });
});
describe("SSE decoding", () => {
  it("handles fragmented CRLF, UTF-8, comments, role events, and DONE", async () => {
    let result = "";
    await consumeStream(
      stream(
        ': heartbeat\r\n\r\ndata: {"choices":[{"delta":{"role":"assistant"}}]}\r\n\r\ndata: {"choices":[{"delta":{"content":"Hi 🌱"}}]}\r\n\r\ndata: [DONE]\r\n\r\n',
        true,
      ),
      (text) => (result += text),
    );
    expect(result).toBe("Hi 🌱");
  });
  it("accepts a final completion event without a blank line", async () => {
    await expect(
      consumeStream(
        stream('data: {"choices":[{"delta":{},"finish_reason":"stop"}]}'),
        () => {},
      ),
    ).resolves.toBeUndefined();
  });
  it("reports truncated responses without silently marking them complete", async () => {
    await expect(
      consumeStream(
        stream('data: {"choices":[{"delta":{"content":"partial"}}]}\n\n'),
        () => {},
      ),
    ).rejects.toThrow("unexpectedly");
  });
  it("reports server errors within a stream", async () => {
    await expect(
      consumeStream(
        stream('data: {"error":{"message":"Model failed"}}\n\n'),
        () => {},
      ),
    ).rejects.toThrow("Model failed");
  });
});
it("sends the system prompt and history, excluding internal metadata", async () => {
  const fetcher = vi
    .fn()
    .mockResolvedValue(new Response(stream("data: [DONE]\n\n")));
  vi.stubGlobal("fetch", fetcher);
  const signal = new AbortController().signal;
  await chat(
    defaults,
    [{ id: "1", role: "user", content: "Hello" }],
    signal,
    () => {},
  );
  const [url, request] = fetcher.mock.calls[0];
  expect(url).toBe("http://127.0.0.1:8080/v1/chat/completions");
  expect(request.signal).toBe(signal);
  expect(JSON.parse(request.body).messages).toEqual([
    { role: "system", content: defaults.systemPrompt },
    { role: "user", content: "Hello" },
  ]);
});
it("surfaces Flare model-not-loaded errors", async () => {
  vi.stubGlobal(
    "fetch",
    vi
      .fn()
      .mockResolvedValue(
        new Response(
          JSON.stringify({ error: { message: "No model loaded" } }),
          { status: 503 },
        ),
      ),
  );
  await expect(
    chat(defaults, [], new AbortController().signal, () => {}),
  ).rejects.toThrow("No model loaded");
});
it("reads the advertised model list", async () => {
  vi.stubGlobal(
    "fetch",
    vi
      .fn()
      .mockResolvedValue(
        new Response(JSON.stringify({ data: [{ id: "flare-local" }] })),
      ),
  );
  expect(await getModels(defaults.endpoint)).toEqual(["flare-local"]);
});
it("recovers safely from corrupt storage", () => {
  expect(restore("{bad").settings).toEqual(defaults);
  expect(
    restore(JSON.stringify({ conversations: [{ id: "invalid" }] }))
      .conversations,
  ).toEqual([]);
  expect(
    restore(
      JSON.stringify({ settings: { endpoint: "https://remote.example" } }),
    ).settings,
  ).toEqual(defaults);
});
