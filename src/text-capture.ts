import { useEffect, useRef, useState } from "react";
import { MAX_CONTEXT_CHARS } from "./browser-context";
import { capture, type Captured } from "./host/capture";
import { overLimit, type TextDraft } from "./text-actions";

export type CaptureSource = "camera" | "photo";
type CapturedText = Pick<TextDraft, "text" | "source" | "missing">;

/** What the user should know is missing from a text that was read. */
export function missingFrom(
  { truncated, empty }: Captured,
  source: CaptureSource,
) {
  const [one, many] =
    source === "camera" ? ["page", "pages"] : ["photo", "photos"];
  return [
    truncated &&
      `There was more text. Only the first ${MAX_CONTEXT_CHARS.toLocaleString()} characters are here.`,
    empty > 0 && `No text was found in ${empty} ${empty === 1 ? one : many}.`,
  ]
    .filter(Boolean)
    .join(" ");
}

/** A text with what was read after it. */
export const added = (
  draft: Pick<TextDraft, "text" | "missing">,
  read: CapturedText,
): CapturedText => ({
  ...read,
  text: `${draft.text.trimEnd()}\n\n${read.text}`,
  missing: [...new Set([draft.missing, read.missing])]
    .filter(Boolean)
    .join(" "),
});

/**
 * Reads text from the camera or photos into the draft. The app holds this and
 * not the dialog, so closing the dialog while text is being read loses nothing.
 * `available` is false everywhere but in the app on iPhone and iPad.
 */
export function useTextCapture(
  draft: TextDraft,
  onChange: (change: Partial<TextDraft>) => void,
) {
  const [reading, setReading] = useState<CaptureSource | null>(null);
  const [error, setError] = useState("");
  // Text that was read while there was already some. The user decides.
  const [waiting, setWaiting] = useState<CapturedText | null>(null);
  // The user can go on typing while text is being read.
  const latest = useRef(draft);
  useEffect(() => {
    latest.current = draft;
  }, [draft]);

  async function read(source: CaptureSource) {
    if (!capture || reading) return;
    setReading(source);
    setError("");
    try {
      const found = await (source === "camera"
        ? capture.scanText()
        : capture.textFromPhoto());
      if (found === "cancelled") return;
      const missing = missingFrom(found, source);
      const text = { text: found.text, source, missing };
      if (latest.current.text.trim()) setWaiting(text);
      else onChange(text);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setReading(null);
    }
  }
  function decide(choice: "add" | "replace" | "discard") {
    if (!waiting) return;
    if (choice === "add") onChange(added(draft, waiting));
    if (choice === "replace") onChange(waiting);
    setWaiting(null);
  }
  return {
    available: !!capture,
    reading,
    error,
    waiting,
    /** Whether adding what was read makes the text too long to use. */
    tooLongToAdd: !!waiting && overLimit(added(draft, waiting).text) > 0,
    read,
    decide,
    /** The user has seen why the last try gave no text. */
    clearError: () => setError(""),
  };
}
export type TextCapture = ReturnType<typeof useTextCapture>;
