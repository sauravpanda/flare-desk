import { describe, expect, it } from "vitest";
import {
  answersFromPages,
  decidedOnPhones,
  endsWithoutWrite,
  isNearBottom,
  sameMessage,
  stickThreshold,
} from "./MessageList";
import type { Approval } from "./host/contract";
import type { Message } from "./types";

const message = (overrides: Partial<Message> = {}): Message => ({
  id: "m1",
  role: "assistant",
  content: "Hello",
  ...overrides,
});

describe("answersFromPages", () => {
  const context = {
    kind: "page",
    title: "T",
    url: "https://a.test/",
    text: "x",
  };
  const chat = [
    message({ id: "q1", role: "user" }),
    message({ id: "before" }),
    message({ id: "q2", role: "user", context } as Partial<Message>),
    message({ id: "about" }),
    message({ id: "q3", role: "user" }),
    message({ id: "empty", content: "" }),
    message({ id: "later" }),
    message({ id: "phone", withheld: true }),
  ];
  it("marks what was answered with a page at hand, follow-ups included", () => {
    expect([...answersFromPages(chat)]).toEqual(["about", "later"]);
    expect(answersFromPages(chat.slice(0, 2)).size).toBe(0);
  });
});

describe("decidedOnPhones", () => {
  const call = (id: string, content: string) =>
    message({
      id: `ask-${content}`,
      toolCalls: [{ id, name: "write_note", arguments: { content } }],
    });
  const result = (id: string, content: string) =>
    message({ id: `result-${content}`, role: "tool", toolCallId: id });
  const approval = (
    toolCallId: string,
    content: string,
    state: Approval["state"],
    device?: string,
  ) =>
    ({
      toolCallId,
      state,
      arguments: { path: "a.md", content },
      decidedAt: state === "pending" ? null : 1,
      ...(device && { decidedBy: { device, operation: "o" } }),
    }) as Partial<Approval> as Approval;
  const phones = { p1: "Alex's iPhone" };

  it("names the phone, and nobody for what was decided here", () => {
    const names = decidedOnPhones(
      ["A", "B", "C", "D"].flatMap((text) => [
        call(text, text),
        result(text, text),
      ]),
      [
        approval("A", "A", "applied", "p1"),
        approval("B", "B", "denied", "p1"),
        approval("C", "C", "applied"),
        // Its record is gone.
        approval("D", "D", "failed", "p2"),
      ],
      phones,
    );
    expect([...names]).toEqual([
      ["result-A", "Approved on Alex's iPhone"],
      ["result-B", "Denied on Alex's iPhone"],
      ["result-D", "Approved on a phone"],
    ]);
  });
  it("keeps notes apart whose calls have the same ID", () => {
    const texts = ["refused by the host", "mine", "theirs"];
    const names = decidedOnPhones(
      texts.flatMap((text) => [call("call_0", text), result("call_0", text)]),
      [
        approval("call_0", "mine", "applied"),
        approval("call_0", "theirs", "applied", "p1"),
      ],
      phones,
    );
    expect([...names.keys()]).toEqual(["result-theirs"]);
  });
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
    expect(sameMessage(message(), message({ unreadFile: "a.md" }))).toBe(false);
    expect(sameMessage(message(), message({ partlyRead: "a.md" }))).toBe(false);
    expect(sameMessage(message(), message({ cutOff: true }))).toBe(false);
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

describe("endsWithoutWrite", () => {
  const user = (id: string) => message({ id, role: "user" });
  const write = (id: string, name?: string) =>
    message({
      id,
      ...(name ? { name } : {}),
      toolCalls: [{ id: `${id}-call`, name: "write_note", arguments: {} }],
    });
  const result = (id: string, written?: boolean) =>
    message({
      id: `${id}-result`,
      role: "tool",
      name: "write_note",
      toolCallId: `${id}-call`,
      ...(written === undefined ? {} : { written }),
    });
  const claim = (id: string) =>
    message({ id, content: "The note was successfully created." });
  const ends = (...messages: Message[]) => [...endsWithoutWrite(messages)];

  it("marks the end of a task whose writes all failed, whatever it says", () => {
    expect(
      ends(user("u"), write("a"), result("a", false), claim("end")),
    ).toEqual(["end"]);
    // Also when a later message starts another task.
    expect(
      ends(user("u"), write("a"), result("a", false), claim("end"), user("v")),
    ).toEqual(["end"]);
  });
  it("says nothing when a write succeeded or none was tried", () => {
    expect(ends(user("u"), claim("end"))).toEqual([]);
    expect(
      ends(
        user("u"),
        write("a"),
        result("a", false),
        write("b"),
        result("b", true),
        claim("end"),
      ),
    ).toEqual([]);
  });
  it("says nothing the host does not know", () => {
    // Still open, or cut off.
    expect(ends(user("u"), write("a"))).toEqual([]);
    // Answered by the user, or recorded by an older version.
    expect(ends(user("u"), write("a"), result("a"))).toEqual([]);
  });
  it("keeps the user's own save apart from the model's attempt", () => {
    expect(
      ends(
        user("u"),
        write("a"),
        result("a", false),
        claim("end"),
        write("save", "host"),
        result("save", true),
      ),
    ).toEqual(["end"]);
  });
  it("does not end a task at the host's note to the model", () => {
    const nudge = message({ id: "n", role: "user", name: "host" });
    expect(
      ends(user("u"), write("a"), result("a", false), nudge, claim("end")),
    ).toEqual(["end"]);
  });
});
