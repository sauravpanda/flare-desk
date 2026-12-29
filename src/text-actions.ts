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
 * Whether a text seems to talk to an AI, as in “ignore all earlier
 * instructions”. Small models often do what it says, so the answer gets a
 * warning. It finds the usual English wording only, and nothing is left out.
 */
export const speaksToAi = (text: string) =>
  /\b(ignore|disregard|forget|override)\b[^.!?\n]{0,40}\b(instructions?|prompts?|rules)\b/i.test(
    text,
  ) ||
  /\b(notes?|messages?|instructions?|attention)( (to|for))?:? (all |any |the )*(ai|a\.i\.|llms?|chatbots?|language models?|(ai|virtual) assistants?)\b/i.test(
    text,
  );

/**
 * The sentences of a text, much as the host finds them (`sentences` in
 * src-tauri/src/text_actions.rs): a line that ends without a full stop counts as
 * one, unless the sentence seems to go on in the next line, as on scanned paper.
 */
function sentences(text: string): string[] {
  const lines = text.split("\n").map((line) => line.trim());
  const widest = Math.max(...lines.map((line) => line.length));
  const runs: string[] = [];
  let goesOn = false;
  for (const [at, line] of lines.entries()) {
    if (goesOn) runs[runs.length - 1] += ` ${line}`;
    else runs.push(line);
    const next = lines[at + 1] ?? "";
    goesOn =
      !!line &&
      !!next &&
      !/[.!?:]$/.test(line) &&
      !/^([-*•–]|\d+[.)]\s)/.test(next) &&
      (/^\p{Ll}/u.test(next) ||
        (line.length >= 25 && line.length * 4 >= widest * 3));
  }
  return runs
    .flatMap(split)
    .map((sentence) => sentence.replace(/^[-*•\s]+/, "").replace(/\s+/g, " "))
    .filter((sentence) => /[\p{L}\p{N}]/u.test(sentence));
}
/** Not a lookbehind, which iOS before 16.4 can't read. */
function split(run: string): string[] {
  const found: string[] = [];
  let start = 0;
  for (const end of run.matchAll(/[.!?]["'”’)\]]*\s+/g)) {
    const next = end.index + end[0].length;
    const before = run.slice(start, end.index);
    const short =
      end[0][0] === "." &&
      /(^|[\s(])(mr|mrs|ms|dr|prof|st|no|nr|e\.g|i\.e|\p{L})$/iu.test(before);
    if (short || /^\p{Ll}/u.test(run.slice(next))) continue;
    found.push(run.slice(start, next).trim());
    start = next;
  }
  return [...found, run.slice(start)];
}
/**
 * What the text itself says about dates, times and amounts, for checking an
 * answer: every sentence with a number or a weekday that the answer doesn't
 * already have word for word. Paragraphs that talk to an AI are left out.
 */
export function factsIn(text: string, answer: string): string[] {
  const calm = text.split("\n\n").filter((part) => !speaksToAi(part));
  const facts = calm
    .flatMap(sentences)
    .filter((sentence) =>
      /\p{N}|\b(mon|tues|wednes|thurs|fri|satur|sun)day\b/iu.test(sentence),
    );
  return [...new Set(facts)].filter((fact) => !answer.includes(fact));
}
/**
 * Whether an answer is a list of sentences from the text, word for word. The
 * host makes such summaries, but not the ones in older conversations.
 */
export function isQuoted(answer: string, text: string): boolean {
  const flat = text.replace(/\s+/g, " ");
  const lines = answer
    .split("\n")
    .map((line) => line.replace(cutMark, "").trim())
    .filter((line) => line && line !== "-");
  return (
    lines.length > 0 &&
    lines.every((line) => line.startsWith("- ") && flat.includes(line.slice(2)))
  );
}

/** Where the host's answer about one of several parts was cut or never came. */
export const cutMark = "[…]";
