import { Lightbulb, Reply, ScrollText } from "lucide-react";
import { MAX_CONTEXT_CHARS } from "./browser-context";
import { chatTitle } from "./chat-title";
import type { AttachedText, Message, TextAction, TextSource } from "./types";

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
    action: "summary",
    icon: ScrollText,
    label: "Summarise",
    detail: "The main points",
    asked: "Summarise this text",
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
 * Whether a text seems to talk to an AI, for answers from versions before the
 * host recorded that (`TextCheck`). Never used for an answer that has a record.
 */
export const speaksToAi = (text: string) =>
  /\b(ignore|disregard|forget|override)\b[^.!?\n]{0,40}\b(instructions?|prompts?|rules)\b/i.test(
    text,
  ) ||
  /\b(notes?|messages?|instructions?|attention)( (to|for))?:? (all |any |the )*(ai|a\.i\.|llms?|chatbots?|language models?|(ai|virtual) assistants?)\b/i.test(
    text,
  );

/** A sentence of the text, with those of a list that it introduces. */
export type Quote = { text: string; items: string[] };
/** What an answer that quotes the text shows, as the host wrote it. */
export function quotesIn(answer: string): Quote[] {
  const quotes: Quote[] = [];
  for (const line of answer.split("\n")) {
    const text = line.replace(/^\s*- /, "").trim();
    if (!text || text === "-") continue;
    const last = quotes.at(-1);
    if (last && line.startsWith("  - ")) last.items.push(text);
    // Another part of the text may go on with the same list.
    else if (last?.text !== text) quotes.push({ text, items: [] });
  }
  return quotes;
}
/** The facts that an answer doesn't have already, word for word. */
export function factsBeside(facts: string[], answer: string): Quote[] {
  const key = (text: string, item: string) => `${text}\n${item}`;
  const shown = new Set(
    quotesIn(answer).flatMap(({ text, items }) => [
      text,
      ...items.map((item) => key(text, item)),
    ]),
  );
  return facts
    .flatMap((fact) => quotesIn(`- ${fact}`))
    .flatMap(({ text, items }) => {
      if (!items.length) return shown.has(text) ? [] : [{ text, items }];
      const left = items.filter((item) => !shown.has(key(text, item)));
      return left.length ? [{ text, items: left }] : [];
    });
}

/** Where the host's answer about one of several parts was cut or never came. */
export const cutMark = "[…]";
