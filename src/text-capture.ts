import { useEffect, useRef, useState } from "react";
import { MAX_CONTEXT_CHARS } from "./browser-context";
import { capture, type Captured } from "./host/capture";
import { emptyDraft, overLimit, type TextDraft } from "./text-actions";

export type CaptureSource = "camera" | "photo";
type CapturedText = Pick<TextDraft, "text" | "source" | "missing" | "shared">;

/** What the user should know is missing from a text that was read. */
export function missingFrom(
  { truncated, empty }: Captured,
  source: CaptureSource | "shared",
) {
  const [one, many] =
    source === "photo" ? ["photo", "photos"] : ["page", "pages"];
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
  draft: Pick<TextDraft, "text" | "missing" | "shared">,
  read: CapturedText,
): CapturedText => ({
  ...read,
  text: `${draft.text.trimEnd()}\n\n${read.text}`,
  missing: [...new Set([draft.missing, read.missing])]
    .filter(Boolean)
    .join(" "),
  shared: withOther(read.shared ?? draft.shared),
});
const withOther = (shared: TextDraft["shared"]) =>
  shared && { ...shared, alone: false };

/**
 * Brings text from the camera, from photos and from other apps into the draft.
 * The app holds this and not the dialog, so closing the dialog while text is
 * being read loses nothing.
 * `available` is false everywhere but in the app on iPhone and iPad.
 *
 * A text that another app shared comes when the app starts and each time it is
 * shown again, once `ready`. `onShared` then opens the dialog. The host keeps
 * the text until it was sent or the user chose not to use it, and gives the
 * next one only then.
 */
export function useTextCapture(
  draft: TextDraft,
  onChange: (change: Partial<TextDraft>) => void,
  ready: boolean,
  onShared: () => void,
) {
  const [reading, setReading] = useState<CaptureSource | null>(null);
  const [error, setError] = useState("");
  // Text that was read while there was already some. The user decides.
  const [waiting, setWaiting] = useState<CapturedText | null>(null);
  // The user can go on typing while text is being read.
  const latest = useRef({ draft, reading, waiting, ready });
  useEffect(() => {
    latest.current = { draft, reading, waiting, ready };
  });
  // Shared texts that are sent or not wanted. Deleting one can fail, and then
  // it must not come again.
  const finished = useRef(new Set<string>());
  // What this visit has already opened the dialog for.
  const shown = useRef(new Set<string>());
  // Whether the error is about a shared text.
  const failed = useRef(false);
  const checking = useRef<"no" | "yes" | "again">("no");

  /** Shows the oldest shared text, unless this visit already did. */
  async function check() {
    if (!capture || !latest.current.ready) return;
    if (checking.current !== "no") {
      checking.current = "again";
      return;
    }
    do {
      checking.current = "yes";
      let news: string | null;
      try {
        news = await nextShared();
        // It could be read after all.
        if (failed.current) setError("");
        failed.current = false;
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
        failed.current = true;
        news = "error";
      }
      if (news && !shown.current.has(news)) {
        shown.current.add(news);
        onShared();
      }
      // A check that came meanwhile.
    } while ((checking.current as string) === "again");
    checking.current = "no";
  }
  /** Puts the oldest shared text into the draft, or asks. Gives its id. */
  async function nextShared() {
    let found = await capture!.nextShared();
    for (const tried = new Set<string>(); found;) {
      if (!finished.current.has(found.id) || tried.has(found.id)) break;
      tried.add(found.id);
      await capture!.sharedDone(found);
      found = await capture!.nextShared();
    }
    const now = latest.current;
    if (!found || finished.current.has(found.id) || !now.ready) return null;
    const { id } = found;
    if ([now.draft.shared?.id, now.waiting?.shared?.id].includes(id)) return id;
    // One question at a time. This one comes after it.
    if (shown.current.has(id) || now.reading || now.waiting) return null;
    take({
      text: found.text,
      source: "shared",
      missing: missingFrom(found, "shared"),
      shared: { id, alone: true },
    });
    return id;
  }
  /** The user has used this text or doesn't want it, so the host can forget it. */
  function finish(shared: TextDraft["shared"]) {
    if (!capture || !shared) return Promise.resolve();
    finished.current.add(shared.id);
    // If this fails, the next check tries again.
    return capture.sharedDone(shared).catch(() => {});
  }
  function take(text: CapturedText) {
    if (latest.current.draft.text.trim()) setWaiting(text);
    else onChange(text);
  }
  const checkNow = useRef(check);
  useEffect(() => {
    checkNow.current = check;
  });
  // Also after a question or a scan, which a shared text had to wait for.
  useEffect(() => {
    if (ready && !reading && !waiting) void checkNow.current();
  }, [ready, reading, waiting]);
  useEffect(() => {
    if (!capture) return;
    const back = () => {
      if (document.visibilityState !== "visible") return;
      shown.current.clear();
      void checkNow.current();
    };
    document.addEventListener("visibilitychange", back);
    return () => document.removeEventListener("visibilitychange", back);
  }, []);

  async function read(source: CaptureSource) {
    if (!capture || reading) return;
    setReading(source);
    setError("");
    failed.current = false;
    try {
      const found = await (source === "camera"
        ? capture.scanText()
        : capture.textFromPhoto());
      if (found === "cancelled") return;
      const missing = missingFrom(found, source);
      take({ text: found.text, source, missing, shared: null });
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setReading(null);
    }
  }
  function decide(choice: "add" | "replace" | "discard") {
    if (!waiting) return;
    if (choice === "add") onChange(added(draft, waiting));
    if (choice === "replace") {
      void finish(draft.shared);
      onChange(waiting);
    }
    if (choice === "discard") void finish(waiting.shared);
    setWaiting(null);
  }
  /** Empties the draft, and goes on to the next shared text. */
  function discardShared() {
    const { text, source, missing, shared } = emptyDraft;
    void finish(draft.shared).then(() => checkNow.current());
    onChange({ text, source, missing, shared });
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
    check: () => void check(),
    /** The host has accepted a message with this shared text. */
    sent: (shared: TextDraft["shared"]) => void finish(shared),
    discardShared,
    /** The user has seen why the last try gave no text. */
    clearError: () => setError(""),
  };
}
export type TextCapture = ReturnType<typeof useTextCapture>;
