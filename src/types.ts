export type PageContext = {
  kind: "page" | "selection";
  title: string;
  url: string;
  text: string;
};
/** What the user can have done with a text. */
export type TextAction = "summary" | "explain" | "reply";
/** How a text got here. */
export type TextSource = "pasted" | "camera" | "photo" | "shared";
/** A text the user already had. Somebody else may have written it. */
export type AttachedText = {
  kind: "text";
  text: string;
  source: TextSource;
  action?: TextAction;
  /** What a drafted reply should say. */
  say?: string;
};
/** One tool invocation the model asked for; a `tool` message answers it. */
export type ToolCall = {
  id: string;
  name: string;
  arguments: Record<string, unknown>;
};
export type Message = {
  id: string;
  /** `tool` messages carry a tool result for one of the preceding assistant message's calls. */
  role: "user" | "assistant" | "tool";
  content: string;
  interrupted?: boolean;
  context?: PageContext | AttachedText;
  /** Assistant only: calls the host validated and acted on (or rejected). */
  toolCalls?: ToolCall[];
  /** Tool results only. */
  toolCallId?: string;
  /** The tool a result answers; on a user message, `host` marks a note the host wrote. */
  name?: string;
  /** Tool results only: the call was rejected or failed; `content` says why. */
  isError?: boolean;
  /** Tool results only: the files really read or matched, recorded by the host. */
  sources?: string[];
  /** Results of a write only: whether the host knows it wrote the file. */
  written?: boolean;
  /** Assistant only: a file the user named, when the task read and searched nothing. */
  unreadFile?: string;
  /** Assistant only: a phone asked, so earlier file and page contents were left out. */
  withheld?: boolean;
  /** User only: the ID of the paired phone that wrote this; empty after an import. */
  phone?: string;
  /** Assistant only: a file the app opened for this answer but read only the first part of. */
  partlyRead?: string;
  /** Assistant only: the text was too long to read at once. This is the part read last. */
  parts?: { part: number; of: number };
  /** Assistant only: the reply reached its length limit, so it may stop in the middle. */
  cutOff?: boolean;
  /** Assistant only: what the host found out about the text. Older answers have none. */
  textCheck?: TextCheck;
  /** The host's own notes only: the emails that the model got for the answer. */
  mail?: MailSource[];
};
/** What the host found out about the user's text, without a model. */
export type TextCheck = {
  /** The answer is a list of quotes, so it is never read as Markdown. */
  quotes: boolean;
  /** Every line of the finished answer is a whole sentence of the text. */
  exact: boolean;
  /** The model didn't get a paragraph that seems to give orders to an AI. */
  leftOut: boolean;
  /** What the model did get still seems to give such orders. */
  suspicious: boolean;
  /**
   * The text's own sentences with a number or a weekday. Those of a list follow
   * the line that introduces them, each as "\n  - " and the sentence.
   */
  facts: string[];
};
/** An email as the host recorded it. Its text is never stored. */
export type MailSource = {
  id: string;
  name: string;
  address: string;
  /** The sender may be posing as someone else. */
  suspicious?: boolean;
  subject: string;
  date: number;
  /** The model didn't get all of its text. */
  cut?: boolean;
  /** Something that looks like an earlier mail was left out. */
  quoted?: boolean;
};
export type Conversation = {
  id: string;
  title: string;
  messages: Message[];
  updatedAt: number;
};
/** Where generation runs: a loopback Flare server, or in-process (app only). */
export type RuntimeKind = "http" | "native";
import type { Appearance } from "./theme";
export type Settings = {
  endpoint: string;
  model: string;
  systemPrompt: string;
  /** Absent in the browser host and in settings saved by older versions. */
  runtime?: RuntimeKind;
  /** On-device runtime: a GGUF model and its tokenizer.json. */
  modelPath?: string | null;
  tokenizerPath?: string | null;
  /** Light, dark, or follow the system (the default). */
  appearance?: Appearance;
};
export const defaults: Settings = {
  endpoint: "http://127.0.0.1:8080",
  model: "flare-local",
  systemPrompt:
    "You are Flare, a helpful desktop assistant. Be clear, thoughtful, and concise.",
};
