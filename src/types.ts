export type PageContext = {
  kind: "page" | "selection";
  title: string;
  url: string;
  text: string;
};
export type Message = {
  id: string;
  role: "user" | "assistant";
  content: string;
  interrupted?: boolean;
  context?: PageContext;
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
