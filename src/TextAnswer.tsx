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
import { Quotes } from "./Quotes";
import {
  cutMark,
  factsBeside,
  plainText,
  quotesIn,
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
  const { content, parts, interrupted, textCheck: check } = message;
  // Quotes are the text's own characters, not Markdown.
  const text = check?.quotes ? content.trim() : plainText(content);
  const exact = !!check?.exact && !interrupted;
  const facts = factsBeside(check?.facts ?? [], content);
  const count = facts.reduce((sum, f) => sum + (f.items.length || 1), 0);
  // A quote may have the mark in it, but then not alone.
  const gaps = check?.quotes
    ? quotesIn(content).some((quote) => quote.text === cutMark)
    : content.includes(cutMark);
  const suspicious = check ? check.suspicious : speaksToAi(about);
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
          {check?.quotes &&
            message.cutOff &&
            "The model’s choice of sentences was cut short, so more may be missing. "}
          {parts &&
            gaps &&
            `At ${cutMark} the model’s answer was cut or didn’t come, so something is missing there. `}
          {exact
            ? "These sentences are word for word from your text. A small model chose them, so something important may be missing. Read around them in your text."
            : "Small models make mistakes. Check this against your text."}
          {action === "reply" && " It’s only a draft: Flare doesn’t send it."}
        </span>
      </p>
      {suspicious && (
        <p className="text-warning">
          <ShieldAlert size={12} aria-hidden="true" />
          <span>
            Your text seems to give instructions to an AI. The model may have
            followed them, so don’t call, pay or click because of this answer.
          </span>
        </p>
      )}
      {check?.leftOut && (
        <p className="text-warning">
          <ShieldAlert size={12} aria-hidden="true" />
          <span>
            {suspicious
              ? "Flare also kept a paragraph with such instructions from the model. Read it yourself under “Your text”."
              : "Part of your text seems to give instructions to an AI, so Flare kept that paragraph from the model. Read it yourself under “Your text”, and don’t call, pay or click because of it."}
          </span>
        </p>
      )}
      {facts.length > 0 && (
        <details className="text-facts">
          <summary>
            {count} {exact && "more "}
            {count === 1 ? "sentence" : "sentences"} from your text with a
            number or a weekday
          </summary>
          <Quotes quotes={facts} />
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
