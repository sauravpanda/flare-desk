import { useEffect, useRef, useState } from "react";
import { FileText, TextSelect, X } from "lucide-react";
import { captureContext } from "./browser-context";
import type { PageContext } from "./types";
export default function ContextAttachment({
  value,
  onChange,
  busy,
}: {
  value: PageContext | null;
  onChange: (context: PageContext | null) => void;
  busy: boolean;
}) {
  const [notes, setNotes] = useState<string[]>([]);
  const [error, setError] = useState("");
  const [capturing, setCapturing] = useState(false);
  const generation = useRef(0);
  useEffect(() => {
    const clear = () => {
      generation.current++;
      onChange(null);
      setError("");
      setCapturing(false);
    };
    const updated = (_id: number, info: chrome.tabs.OnUpdatedInfo) => {
      if (info.status === "loading" || info.url) clear();
    };
    chrome.tabs.onActivated.addListener(clear);
    chrome.tabs.onUpdated.addListener(updated);
    return () => {
      generation.current++;
      chrome.tabs.onActivated.removeListener(clear);
      chrome.tabs.onUpdated.removeListener(updated);
    };
  }, [onChange]);
  async function attach(kind: "page" | "selection") {
    const request = ++generation.current;
    setCapturing(true);
    setError("");
    onChange(null);
    try {
      const captured = await captureContext(kind);
      if (request !== generation.current) return;
      setNotes([
        ...(captured.onlySelection
          ? [
              "Only the text you selected is attached, not the whole page. For the whole page, clear the selection and attach again.",
            ]
          : []),
        ...(captured.unreadFrames
          ? [
              "This page has frames that Flare can’t read. Check that the text you need is below.",
            ]
          : []),
      ]);
      onChange(captured.context);
    } catch (e) {
      if (request === generation.current)
        setError(e instanceof Error ? e.message : "Could not read this page.");
    } finally {
      if (request === generation.current) setCapturing(false);
    }
  }
  return (
    <div className="context-attachment">
      <div className="context-actions">
        <button
          type="button"
          disabled={busy || capturing}
          onClick={() => attach("page")}
        >
          <FileText size={13} /> Attach page
        </button>
        <button
          type="button"
          disabled={busy || capturing}
          onClick={() => attach("selection")}
        >
          <TextSelect size={13} /> Attach selection
        </button>
        {capturing && <span role="status">Reading…</span>}
      </div>
      {error && (
        <p role="alert" className="context-error">
          {error}
        </p>
      )}
      {value && (
        <div className="context-preview">
          <div>
            <strong>
              {value.kind === "selection" ? "Selected text" : "Page text"} ·{" "}
              {value.text.length.toLocaleString()} characters
            </strong>
            <button
              type="button"
              aria-label="Remove context"
              onClick={() => onChange(null)}
            >
              <X size={14} />
            </button>
          </div>
          {notes.map((note) => (
            <p key={note} role="status" className="context-note">
              {note}
            </p>
          ))}
          <span>{value.title}</span>
          <small>{value.url}</small>
          <details open>
            <summary>Review text to send</summary>
            <pre>{value.text}</pre>
          </details>
          <small>
            Sent only with your next message and saved in this conversation.
          </small>
        </div>
      )}
    </div>
  );
}
