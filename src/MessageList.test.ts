import { describe, expect, it } from "vitest";
import { isNearBottom, sameMessage, stickThreshold } from "./MessageList";
import type { Message } from "./types";

const message = (overrides: Partial<Message> = {}): Message => ({
  id: "m1",
  role: "assistant",
  content: "Hello",
  ...overrides,
});

describe("sameMessage", () => {
  it("treats a re-published copy of an unchanged message as the same", () => {
    // Every snapshot poll yields fresh objects; finished messages must not
    // count as changed, or each streamed token re-renders the whole list.
    const context = { kind: "page", title: "T", url: "u", text: "x" } as const;
    expect(
      sameMessage(message({ context }), message({ context: { ...context } })),
    ).toBe(true);
  });
  it("notices what a message shows changing", () => {
    expect(sameMessage(message(), message({ content: "Hello there" }))).toBe(
      false,
    );
    expect(sameMessage(message(), message({ interrupted: true }))).toBe(false);
    expect(sameMessage(message(), message({ id: "m2" }))).toBe(false);
    const call = { id: "c1", name: "read_file", arguments: { path: "a.md" } };
    expect(sameMessage(message(), message({ toolCalls: [call] }))).toBe(false);
    expect(
      sameMessage(
        message({ toolCalls: [call] }),
        message({ toolCalls: [{ ...call }] }),
      ),
    ).toBe(true);
    expect(
      sameMessage(
        message({ role: "tool", content: "x" }),
        message({ role: "tool", content: "x", isError: true }),
      ),
    ).toBe(false);
    expect(
      sameMessage(
        message(),
        message({ context: { kind: "page", title: "T", url: "u", text: "x" } }),
      ),
    ).toBe(false);
  });
});

describe("isNearBottom", () => {
  const view = { scrollHeight: 2000, clientHeight: 500 };
  it("follows a reader at or near the end", () => {
    expect(isNearBottom({ ...view, scrollTop: 1500 })).toBe(true);
    expect(isNearBottom({ ...view, scrollTop: 1500 - stickThreshold })).toBe(
      true,
    );
  });
  it("leaves a reader who scrolled up alone", () => {
    expect(
      isNearBottom({ ...view, scrollTop: 1500 - stickThreshold - 1 }),
    ).toBe(false);
    expect(isNearBottom({ ...view, scrollTop: 0 })).toBe(false);
  });
});
