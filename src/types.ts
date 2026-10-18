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
export type Settings = {
  endpoint: string;
  model: string;
  systemPrompt: string;
};
export const defaults: Settings = {
  endpoint: "http://127.0.0.1:8080",
  model: "flare-local",
  systemPrompt:
    "You are Flare, a helpful desktop assistant. Be clear, thoughtful, and concise.",
};
