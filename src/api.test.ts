import { describe, expect, it, vi, afterEach } from "vitest";
import {
  chat,
  checkServer,
  consumeStream,
  getModels,
  normalizeEndpoint,
} from "./api";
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
    "http://192.168.1.20:8080",
    "not an address",
    "",
  ])("rejects %s", (url) => {
    expect(() => normalizeEndpoint(url)).toThrow(
      "Use a local HTTP address, such as http://127.0.0.1:8080.",
    );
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
  it.each([
    ["length", 1],
    ["stop", 0],
  ])("tells a reply that ended with %s apart", async (reason, times) => {
    const cutOff = vi.fn();
    await consumeStream(
      stream(
        `data: {"choices":[{"delta":{"content":"and"},"finish_reason":"${reason}"}]}\n\n`,
      ),
      () => {},
      undefined,
      cutOff,
    );
    expect(cutOff).toHaveBeenCalledTimes(times);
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
  // The server's default would steer answers away from words in the question.
  expect(JSON.parse(request.body).repeat_penalty).toBe(1);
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
describe("a server that can't be used", () => {
  const answer = (body: string | null, init: ResponseInit) =>
    vi.stubGlobal("fetch", async () => new Response(body, init));
  const json = { headers: { "Content-Type": "application/json" } };
  /** A server that lists a model whatever its health report says. */
  const health = (body: string | null, init: ResponseInit) =>
    vi.stubGlobal("fetch", async (url: string) =>
      url.endsWith("/health")
        ? new Response(body, init)
        : new Response('{"data":[{"id":"flare-local"}]}', json),
    );
  const ask = () => chat(defaults, [], new AbortController().signal, () => {});

  it.each([
    ["a web page", "<html>", { headers: { "Content-Type": "text/html" } }],
    ["other JSON", '{"hello":"world"}', json],
    ["null", "null", json],
    ["nothing", null, { status: 404 }],
    ["a refusal", null, { status: 403 }],
  ])("is named when it answers with %s", async (_, body, init) => {
    answer(body, init);
    await expect(getModels(defaults.endpoint)).rejects.toThrow(
      "Something other than a Flare server",
    );
    await expect(ask()).rejects.toThrow("Something other than a Flare server");
  });
  it("is not blamed for its own errors", async () => {
    answer(null, { status: 500 });
    await expect(ask()).rejects.toThrow("Flare returned HTTP 500.");
  });
  it("is explained when it has no model", async () => {
    answer('{"data":[]}', json);
    await expect(getModels(defaults.endpoint)).rejects.toThrow("--model");
    health('{"status":"ok","model":null}', json);
    await expect(checkServer(defaults.endpoint)).rejects.toThrow(
      "no model loaded",
    );
  });
  it("is given the benefit of the doubt without a health report", async () => {
    for (const [body, init] of [
      ['{"status":"ok","model":"flare-local"}', json],
      ['{"status":"ok"}', json],
      ["<html>", {}],
      [null, { status: 404 }],
    ] as const) {
      health(body, init);
      expect(await checkServer(defaults.endpoint)).toEqual(["flare-local"]);
    }
  });
  it("is explained when it goes away during an answer, unlike a stop", async () => {
    const broken = (error: unknown) =>
      vi.stubGlobal("fetch", async () => {
        const body = new ReadableStream({ pull: (c) => c.error(error) });
        const headers = { "Content-Type": "text/event-stream" };
        return new Response(body, { headers });
      });
    broken(new TypeError("network error"));
    await expect(ask()).rejects.toThrow("The response ended unexpectedly.");
    broken(new DOMException("aborted", "AbortError"));
    await expect(ask()).rejects.toThrow("aborted");
  });
  it("is explained when it can't be reached or is too slow", async () => {
    vi.stubGlobal("fetch", () => Promise.reject(new TypeError("fetch failed")));
    await expect(ask()).rejects.toThrow("Could not reach Flare.");
    vi.stubGlobal("fetch", () =>
      Promise.reject(new DOMException("timed out", "TimeoutError")),
    );
    await expect(getModels(defaults.endpoint)).rejects.toThrow(
      "did not answer in time",
    );
  });
});
