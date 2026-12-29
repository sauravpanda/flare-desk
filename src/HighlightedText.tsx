import { useMemo, useRef } from "react";
import { ArrowDown } from "lucide-react";
import { textPieces } from "./text-actions";
import type { TextCheck } from "./types";

/** The user's whole text, as plain text, with what a small model chose in it. */
export function HighlightedText({
  text,
  check,
}: {
  text: string;
  check: TextCheck;
}) {
  const shown = useRef<HTMLDivElement>(null);
  const last = useRef(-1);
  const { pieces } = useMemo(() => textPieces(text, check), [text, check]);
  const next = () => {
    const marks = shown.current!.querySelectorAll("mark");
    last.current = (last.current + 1) % marks.length;
    const mark = marks[last.current];
    // Focus tells a screen reader where to go on.
    mark.focus({ preventScroll: true });
    mark.scrollIntoView({ block: "center" });
  };
  const count = pieces.filter((piece) => piece.kind === "highlight").length;
  return (
    <div className="highlighted-text">
      <div ref={shown} role="group" aria-label="Your whole text">
        {pieces.map(({ kind, start, content }) =>
          kind === "highlight" ? (
            <mark key={start} tabIndex={-1}>
              {content}
            </mark>
          ) : kind === "unread" ? (
            <span key={start} className="unread">
              <small>Not read by the model</small>
              {content}
            </span>
          ) : (
            content
          ),
        )}
      </div>
      {/* A short text shows all of them at once. */}
      {count > 1 && text.length > 1000 && (
        <button type="button" onClick={next}>
          <ArrowDown size={14} aria-hidden="true" /> Next highlight
        </button>
      )}
    </div>
  );
}
