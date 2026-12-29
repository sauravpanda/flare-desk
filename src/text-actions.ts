import { Highlighter, Lightbulb, Reply } from "lucide-react";
import { MAX_CONTEXT_CHARS } from "./browser-context";
import { chatTitle } from "./chat-title";
import type {
  AttachedText,
  Message,
  TextAction,
  TextCheck,
  TextSource,
} from "./types";

/** What the user is putting together, before the host gets it. */
export type TextDraft = {
  text: string;
  source: TextSource;
  action: TextAction;
  /** What a reply should say. */
  say: string;
  /** What is missing from the text, in a sentence for the user. */
  missing: string;
  /**
   * The text that another app shared and that is part of this one. The host keeps
   * it until this is sent. `alone` if the user has put no other text with it.
   */
  shared: { id: string; alone: boolean } | null;
};
export const emptyDraft: TextDraft = {
  text: "",
  source: "pasted",
  action: "summary",
  say: "",
  missing: "",
  shared: null,
};
/** As in the host (src-tauri/src/text_actions.rs), which refuses more. */
export const MAX_SAY_CHARS = 300;

export const textActions = [
  {
    // Older versions wrote a summary, and their conversations have this name.
    action: "summary",
    icon: Highlighter,
    label: "Highlight key points",
    detail: "In your whole text",
    asked: "Highlight the key points of this text",
  },
  {
    action: "explain",
    icon: Lightbulb,
    label: "Explain simply",
    detail: "In easy words",
    asked: "Explain this text simply",
  },
  {
    action: "reply",
    icon: Reply,
    label: "Draft a reply",
    detail: "You check and send it",
    asked: "Draft a reply to this text",
  },
] as const satisfies readonly { action: TextAction; [key: string]: unknown }[];

/** How many characters too long a text is. It is never shortened. */
export const overLimit = (text: string) =>
  Math.max(0, [...text.trim()].length - MAX_CONTEXT_CHARS);

/** The first message of a new conversation about a text, and its title. */
export function textMessage(draft: TextDraft): {
  title: string;
  message: Message;
} {
  const { label, asked } = textActions.find((a) => a.action === draft.action)!;
  const text = draft.text.trim();
  const say = draft.action === "reply" ? draft.say.trim() : "";
  const context: AttachedText = {
    kind: "text",
    source: draft.source,
    action: draft.action,
    text,
    ...(say ? { say } : {}),
  };
  return {
    title: chatTitle(`${label}: ${text.replace(/\s+/g, " ")}`),
    message: {
      id: crypto.randomUUID(),
      role: "user",
      content: say ? `${asked}. It should say: ${say}` : asked,
      context,
    },
  };
}

/** The latest text in a conversation, with what was done with it. */
export function attachedText(messages: Message[]): AttachedText | undefined {
  let latest: AttachedText | undefined;
  for (const { context } of messages)
    if (context?.kind === "text") latest = context;
  return latest;
}

/** An answer as plain text, for messages and notes that show no Markdown. */
export const plainText = (markdown: string) =>
  markdown
    .replace(/\*\*(.+?)\*\*/g, "$1")
    .replace(/^#{1,6} +/gm, "")
    .replace(/ +$/gm, "")
    .trim();

/**
 * Whether a text seems to talk to an AI, as in “ignore all earlier
 * instructions”. Only for answers from older versions: for all others the host
 * decides this, in src-tauri/src/text_actions.rs.
 */
export const speaksToAi = (text: string) =>
  /\b(ignore|disregard|forget|override)\b[^.!?\n]{0,40}\b(instructions?|prompts?|rules)\b/i.test(
    text,
  ) ||
  /\b(notes?|messages?|instructions?|attention)( (to|for))?:? (all |any |the )*(ai|a\.i\.|llms?|chatbots?|language models?|(ai|virtual) assistants?)\b/i.test(
    text,
  );

/** Where the host's answer about one of several parts was cut or never came. */
export const cutMark = "[…]";

export type TextPiece = {
  kind: "plain" | "highlight" | "unread";
  start: number;
  content: string;
};
/**
 * Cuts the whole text at what the host marked in it. If the places don't fit
 * the text, it is all plain, and `fits` is false.
 */
export function textPieces(
  text: string,
  { highlights = [], unread }: TextCheck,
): { fits: boolean; pieces: TextPiece[] } {
  const marked = [
    ...highlights.map((range) => ({ kind: "highlight" as const, range })),
    ...unread.map((range) => ({ kind: "unread" as const, range })),
  ].sort((a, b) => a.range[0] - b.range[0]);
  // Not in the middle of an emoji, which is two units.
  const between = (at: number) =>
    Number.isInteger(at) &&
    !/^[\uD800-\uDBFF][\uDC00-\uDFFF]$/.test(text.slice(at - 1, at + 1));
  const pieces: TextPiece[] = [];
  let end = 0;
  const add = (kind: TextPiece["kind"], to: number) => {
    if (to > end)
      pieces.push({ kind, start: end, content: text.slice(end, to) });
    end = to;
  };
  for (const { kind, range } of marked) {
    const [from, to] = range;
    if (from < end || to <= from || to > text.length || !range.every(between))
      return {
        fits: false,
        pieces: [{ kind: "plain", start: 0, content: text }],
      };
    add("plain", from);
    add(kind, to);
  }
  add("plain", text.length);
  return { fits: true, pieces };
}
