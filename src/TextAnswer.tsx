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
import { cutMark, plainText, speaksToAi, textPieces } from "./text-actions";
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
  const { parts, interrupted, textCheck: check } = message;
  const { highlights } = check ?? {};
  // Without what is around them, highlights could say something else.
  const text = highlights ? about : plainText(message.content);
  return (
    <div className="text-answer">
      <p>
        <AlertTriangle size={12} aria-hidden="true" />
        <span>
          {highlights &&
            "This is your whole text. A small model chose the highlights, so it may have missed something important. "}
          {highlights &&
            (interrupted
              ? "It stopped early, so it didn’t look at the rest. "
              : message.cutOff &&
                "It didn’t finish choosing, so more may be missing. ")}
          {/* The host may have dropped some that don't fit the text. */}
          {highlights &&
            (!highlights.length || !textPieces(about, check!).fits) &&
            "There are no highlights to show. "}
          {!parts || highlights
            ? ""
            : !interrupted
              ? `Your text was long, so Flare read it in ${parts.of} parts. `
              : parts.part < parts.of
                ? `This stopped at part ${parts.part} of ${parts.of}, so the rest of your text is missing here. `
                : `This stopped at the last of ${parts.of} parts, so the end of your text may be missing here. `}
          {parts &&
            !highlights &&
            message.content.includes(cutMark) &&
            `At ${cutMark} the model’s answer was cut or didn’t come, so something is missing there. `}
          {!highlights &&
            "Small models make mistakes. Check this against your text."}
          {action === "reply" && " It’s only a draft: Flare doesn’t send it."}
        </span>
      </p>
      {!!check?.unread.length && (
        <p className="text-warning">
          <ShieldAlert size={12} aria-hidden="true" />
          <span>
            Part of your text seems to give instructions to an AI, so the model
            didn’t get to read it. Be careful with what the text asks you to do.
          </span>
        </p>
      )}
      {(check ? check.suspicious : speaksToAi(about)) && (
        <p className="text-warning">
          <ShieldAlert size={12} aria-hidden="true" />
          <span>
            Your text seems to give instructions to an AI. The model may have
            followed them, so don’t call, pay or click because of this answer.
          </span>
        </p>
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
            {copied === "yes" ? "Copied" : highlights ? "Copy text" : "Copy"}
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
