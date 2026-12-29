import { useEffect, useState } from "react";
import {
  AlertTriangle,
  Check,
  Copy,
  MessageSquare,
  Repeat2,
  Share,
  ShieldAlert,
} from "lucide-react";
import {
  cutMark,
  factsIn,
  isQuoted,
  plainText,
  speaksToAi,
} from "./text-actions";
import type { Message, TextAction } from "./types";

/** What the user can do with an answer about their text, and how far to trust it. */
export function TextAnswer({
  message,
  about,
  action,
  onAsk,
  onReuse,
}: {
  message: Message;
  /** The text that the answer is about. */
  about: string;
  /** Absent for a question in the chat. */
  action?: TextAction;
  onAsk: () => void;
  onReuse: () => void;
}) {
  const [copied, setCopied] = useState<"" | "yes" | "no">("");
  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(""), 3000);
    return () => clearTimeout(timer);
  }, [copied]);
  const text = plainText(message.content);
  const { parts, interrupted } = message;
  const quoted = action === "summary" && isQuoted(message.content, about);
  const facts =
    action === "summary" || action === "explain"
      ? factsIn(about, message.content)
      : [];
  return (
    <div className="text-answer">
      <p>
        <AlertTriangle size={12} aria-hidden="true" />
        <span>
          {!parts
            ? ""
            : !interrupted
              ? `Your text was long, so Flare read it in ${parts.of} parts. `
              : parts.part < parts.of
                ? `This stopped at part ${parts.part} of ${parts.of}, so the rest of your text is missing here. `
                : `This stopped at the last of ${parts.of} parts, so the end of your text may be missing here. `}
          {parts &&
            message.content.includes(cutMark) &&
            `At ${cutMark} the model’s answer was cut or didn’t come, so something is missing there. `}
          {quoted
            ? "These sentences are word for word from your text. A small model chose them, so something important may be missing."
            : "Small models make mistakes. Check this against your text."}
          {action === "reply" && " It’s only a draft: Flare doesn’t send it."}
        </span>
      </p>
      {(message.leftOut || speaksToAi(about)) && (
        <p className="text-warning">
          <ShieldAlert size={12} aria-hidden="true" />
          <span>
            {message.leftOut
              ? "Part of your text seems to give instructions to an AI, so Flare kept that paragraph from the model. Read it yourself under “Your text”, and don’t call, pay or click because of it."
              : "Your text seems to give instructions to an AI. The model may have followed them, so don’t call, pay or click because of this answer."}
          </span>
        </p>
      )}
      {facts.length > 0 && (
        <details className="text-facts">
          <summary>
            {facts.length} {quoted && "more "}
            {facts.length === 1 ? "sentence" : "sentences"} from your text with
            a date, time or number
          </summary>
          <ul>
            {facts.map((fact) => (
              <li key={fact}>{fact}</li>
            ))}
          </ul>
        </details>
      )}
      {action && (
        <div className="message-actions">
          <button
            type="button"
            onClick={() =>
              void navigator.clipboard.writeText(text).then(
                () => setCopied("yes"),
                () => setCopied("no"),
              )
            }
          >
            {copied === "yes" ? (
              <Check size={14} aria-hidden="true" />
            ) : (
              <Copy size={14} aria-hidden="true" />
            )}
            {copied === "yes" ? "Copied" : "Copy"}
          </button>
          {!!navigator.share && (
            <button
              type="button"
              // Closing the share sheet is an error too, but no problem.
              onClick={() => void navigator.share({ text }).catch(() => {})}
            >
              <Share size={14} aria-hidden="true" /> Share
            </button>
          )}
          <button type="button" onClick={onAsk}>
            <MessageSquare size={14} aria-hidden="true" /> Ask about this
          </button>
          <button type="button" onClick={onReuse}>
            <Repeat2 size={14} aria-hidden="true" /> Do something else
          </button>
        </div>
      )}
      <span role="status" className="copy-status">
        {copied === "no" &&
          "Copying didn’t work. Select the text and copy it yourself."}
      </span>
    </div>
  );
}
