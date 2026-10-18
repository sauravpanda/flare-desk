import { defaults, type Conversation, type Settings } from "./types";
import { normalizeEndpoint } from "./api";
import { validateContext } from "./browser-context";
export const storageKey = "flare-desk:v1";
export function restore(raw: string | null): {
  conversations: Conversation[];
  settings: Settings;
} {
  try {
    const value = JSON.parse(raw || "{}");
    const settings = { ...defaults, ...value.settings };
    settings.endpoint = normalizeEndpoint(settings.endpoint);
    if (
      typeof settings.model !== "string" ||
      typeof settings.systemPrompt !== "string"
    )
      throw new Error("Invalid settings");
    const conversations = Array.isArray(value.conversations)
      ? value.conversations.filter(
          (c: Conversation) =>
            typeof c.id === "string" &&
            typeof c.title === "string" &&
            typeof c.updatedAt === "number" &&
            Array.isArray(c.messages) &&
            c.messages.every(
              (m) =>
                typeof m.id === "string" &&
                ["user", "assistant"].includes(m.role) &&
                typeof m.content === "string" &&
                (m.context === undefined || validateContext(m.context)),
            ),
        )
      : [];
    return { settings, conversations };
  } catch {
    return { conversations: [], settings: defaults };
  }
}
export function load() {
  try {
    return restore(localStorage.getItem(storageKey));
  } catch {
    return restore(null);
  }
}
