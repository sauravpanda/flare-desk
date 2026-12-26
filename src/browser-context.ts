import type { PageContext } from "./types";
export const MAX_CONTEXT_CHARS = 12000;
export const isExtension =
  typeof chrome !== "undefined" && Boolean(chrome.runtime?.id);

/**
 * Chat and tool markers inside attached page text (`<|im_end|>`,
 * `</tool_response>`) would end the user's turn or a result as the model
 * reads them. The opening bracket of each becomes `‹`, so the text still
 * reads as what it was while the tokenizer sees no marker. Only what is sent
 * to the model changes; the stored conversation keeps the page as it was.
 * Mirrors `neutralize` in the host (src-tauri/src/tools.rs).
 */
export function neutralizeMarkers(text: string): string {
  return text.replace(
    /<(?=\/?tool_response>|\/?tool_call>|\|[^<]{0,40}?\|>)/g,
    "‹",
  );
}
export function validateContext(value: unknown): value is PageContext {
  if (!value || typeof value !== "object") return false;
  const c = value as PageContext;
  if (
    !["page", "selection"].includes(c.kind) ||
    typeof c.text !== "string" ||
    !c.text.trim() ||
    c.text.length > MAX_CONTEXT_CHARS ||
    typeof c.title !== "string" ||
    c.title.length > 200 ||
    typeof c.url !== "string"
  )
    return false;
  try {
    const url = new URL(c.url);
    return (
      ["http:", "https:"].includes(url.protocol) &&
      !url.username &&
      !url.password &&
      !url.search &&
      !url.hash
    );
  } catch {
    return false;
  }
}

/** What was attached, and what the user should know about it before sending. */
export type Captured = {
  context: PageContext;
  /** The whole page was asked for, but some text on it was selected. */
  onlySelection: boolean;
  /** The page has visible frames; what they show isn't in the text. */
  unreadFrames: boolean;
};

// This function is serialized by Chrome. Keep it self-contained (no module references).
export function readPageContext(
  kind: "page" | "selection",
  limit: number,
): Captured | { error: string } {
  const asked = kind;
  try {
    const excluded =
      'script,style,noscript,template,input,textarea,select,[contenteditable]:not([contenteditable="false"]),[hidden],[aria-hidden="true"]';
    const selection = window.getSelection();
    const editable = [selection?.anchorNode, selection?.focusNode].some(
      (node) =>
        (node instanceof Element ? node : node?.parentElement)?.closest(
          excluded,
        ),
    );
    let text = selection?.toString().trim() ?? "";
    // Selected text is what the user means, whichever button they used. Text
    // selected in a field they are writing in doesn't count.
    if (kind === "page" && text && !editable) kind = "selection";
    // Tiny ones are counters and the like, without anything to read.
    const unreadFrames =
      kind === "page" &&
      [...document.querySelectorAll("iframe,frame")].some((frame) => {
        const { width, height } = frame.getBoundingClientRect();
        return (
          width >= 100 &&
          height >= 50 &&
          !frame.closest('[hidden],[aria-hidden="true"]') &&
          getComputedStyle(frame).visibility === "visible"
        );
      });
    if (kind === "selection") {
      if (editable) throw new Error("Select text outside an editable field.");
      if (!text)
        throw new Error("Select some text on the page first, then try again.");
    } else {
      text = "";
      const walker = document.createTreeWalker(
        document.body,
        NodeFilter.SHOW_TEXT,
        {
          acceptNode(node) {
            const parent = node.parentElement;
            if (
              !parent ||
              parent.closest(excluded) ||
              !parent.getClientRects().length
            )
              return NodeFilter.FILTER_REJECT;
            const style = getComputedStyle(parent);
            return style.visibility === "hidden" ||
              style.visibility === "collapse" ||
              style.display === "none"
              ? NodeFilter.FILTER_REJECT
              : NodeFilter.FILTER_ACCEPT;
          },
        },
      );
      while (walker.nextNode()) {
        const part = walker.currentNode.textContent?.trim();
        if (part) text += `${text ? "\n" : ""}${part}`;
        if (text.length > limit) break;
      }
      if (!text)
        throw new Error(
          unreadFrames
            ? "The text on this page is in a frame, which Flare can’t read. Copy the text into your message instead."
            : "No readable text found. Try selecting text instead.",
        );
    }
    if (text.length > limit)
      throw new Error(
        `This context exceeds ${limit.toLocaleString()} characters. Select a smaller passage instead.`,
      );
    const url = new URL(location.href);
    url.search = "";
    url.hash = "";
    url.username = "";
    url.password = "";
    return {
      context: {
        kind,
        title: document.title.slice(0, 200),
        url: url.href,
        text,
      },
      onlySelection: kind !== asked,
      unreadFrames,
    };
  } catch (error) {
    return {
      error:
        error instanceof Error ? error.message : "Could not read the page.",
    };
  }
}

// Chrome doesn't say which page it is until the toolbar icon was clicked there,
// and for its own pages not even then.
const noAccess =
  "Flare can’t see this page yet. Click the Flare toolbar icon while on this tab, then try again. Chrome’s own pages can’t be attached.";
export async function captureContext(
  kind: "page" | "selection",
): Promise<Captured> {
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  if (tab?.id === undefined) throw new Error("No active page is available.");
  if (!tab.url) throw new Error(noAccess);
  const url = new URL(tab.url);
  if (
    !["http:", "https:"].includes(url.protocol) ||
    url.hostname === "chromewebstore.google.com" ||
    (url.hostname === "chrome.google.com" &&
      url.pathname.startsWith("/webstore"))
  ) {
    throw new Error(
      "Chrome does not allow context capture on this page. Open a regular webpage instead.",
    );
  }
  try {
    const [injection] = await chrome.scripting.executeScript({
      target: { tabId: tab.id },
      func: readPageContext,
      args: [kind, MAX_CONTEXT_CHARS],
    });
    const [current] = await chrome.tabs.query({
      active: true,
      currentWindow: true,
    });
    if (current?.id !== tab.id || current.url !== tab.url)
      throw new Error("The active page changed. Attach the context again.");
    const result = injection?.result;
    if (result && "error" in result) throw new Error(result.error);
    if (!result || !validateContext(result.context))
      throw new Error(
        "No readable context returned. Select a smaller passage and try again.",
      );
    return result;
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    if (/Cannot access|permission|host permission/i.test(message))
      throw new Error(noAccess);
    throw error;
  }
}
