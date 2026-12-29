import { useEffect, useId, useRef } from "react";
import { ArrowRight, ClipboardPaste, Images, ScanText, X } from "lucide-react";
import { MAX_CONTEXT_CHARS } from "./browser-context";
import {
  MAX_SAY_CHARS,
  overLimit,
  textActions,
  type TextDraft,
} from "./text-actions";
import type { TextCapture } from "./text-capture";
import type { TextAction } from "./types";

/** The ways to start with a text, on the phone's empty chat. */
export function TextStart({
  onChoose,
}: {
  onChoose: (action: TextAction) => void;
}) {
  return (
    <section className="text-start" aria-labelledby="text-start-title">
      <h2 id="text-start-title">Got an email, a letter or notes?</h2>
      <div className="text-start-actions">
        {textActions.map(({ action, icon: Icon, label, detail }) => (
          <button key={action} type="button" onClick={() => onChoose(action)}>
            <Icon size={20} aria-hidden="true" />
            <strong>{label}</strong>
            <span>{detail}</span>
          </button>
        ))}
      </div>
    </section>
  );
}

/**
 * Takes a text and what to do with it. Everything typed here is kept by the
 * app until the host has it, so closing this loses nothing.
 */
export function TextActionsDialog({
  draft,
  onDevice,
  busy,
  error,
  capture,
  onChange,
  onStart,
  onClose,
}: {
  draft: TextDraft;
  /** The model runs on this phone, and not on a server. */
  onDevice: boolean;
  /** Another answer is being written, so this one can't start yet. */
  busy: boolean;
  /** Why the host refused it. */
  error: string;
  capture: TextCapture;
  onChange: (change: Partial<TextDraft>) => void;
  onStart: () => void;
  onClose: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const field = useRef<HTMLTextAreaElement>(null);
  const limitId = useId();
  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  const over = overLimit(draft.text);
  const { reading, waiting } = capture;
  const question = useRef<HTMLParagraphElement>(null);
  useEffect(() => {
    if (waiting) question.current?.focus();
  }, [waiting]);
  const canPaste = !draft.text && !!navigator.clipboard?.readText;
  const title = useRef<HTMLHeadingElement>(null);
  function decide(choice: "add" | "replace" | "discard") {
    capture.decide(choice);
    // The question goes away, and the screen would stay far below the text.
    title.current?.focus();
  }
  function discardShared() {
    capture.discardShared();
    title.current?.focus();
  }
  function close() {
    capture.clearError();
    onClose();
  }
  async function paste() {
    // iOS asks first. Without a text, the field is there for the usual way.
    const text = await navigator.clipboard.readText().catch(() => "");
    if (text.trim())
      onChange({ text, source: "pasted", missing: "", shared: null });
    else field.current?.focus();
  }
  return (
    <dialog
      ref={dialog}
      className="text-dialog"
      aria-labelledby="text-dialog-title"
      onCancel={(e) => {
        e.preventDefault();
        close();
      }}
    >
      <form
        onSubmit={(e) => {
          e.preventDefault();
          onStart();
        }}
      >
        <div className="dialog-heading">
          <h2 ref={title} id="text-dialog-title" tabIndex={-1}>
            Your text
          </h2>
          <button
            type="button"
            className="icon-button"
            aria-label="Close"
            onClick={close}
          >
            <X size={20} />
          </button>
        </div>
        {(canPaste || capture.available) && !waiting && (
          <div className="text-sources">
            {canPaste && (
              <button
                type="button"
                className="secondary"
                onClick={() => void paste()}
              >
                <ClipboardPaste size={16} aria-hidden="true" /> Paste
              </button>
            )}
            {capture.available && (
              <>
                <button
                  type="button"
                  className="secondary"
                  disabled={!!reading}
                  onClick={() => void capture.read("camera")}
                >
                  <ScanText size={16} aria-hidden="true" /> Scan
                </button>
                <button
                  type="button"
                  className="secondary"
                  disabled={!!reading}
                  onClick={() => void capture.read("photo")}
                >
                  <Images size={16} aria-hidden="true" /> From a photo
                </button>
              </>
            )}
          </div>
        )}
        {reading && (
          <p className="dialog-intro text-reading" role="status">
            <span className="text-spinner" aria-hidden="true" />
            {reading === "camera"
              ? "Reading the text of your scan…"
              : "Reading the text of your photos…"}
          </p>
        )}
        {capture.error && (
          <p className="dialog-error" role="alert">
            {capture.error}
          </p>
        )}
        {waiting && (
          <div className="text-waiting">
            <p ref={question} tabIndex={-1}>
              {waiting.shared && "Another app shared a text. "}
              You already have a text here. What should happen with the new one?
            </p>
            <blockquote>{waiting.text}</blockquote>
            {waiting.missing && <p>{waiting.missing}</p>}
            {capture.tooLongToAdd && (
              <p>
                Together they are too long, so you would have to remove some.
              </p>
            )}
            <div className="text-sources">
              <button
                type="button"
                className="secondary"
                onClick={() => decide("add")}
              >
                Add it below
              </button>
              <button
                type="button"
                className="secondary"
                onClick={() => decide("replace")}
              >
                Replace my text
              </button>
              <button
                type="button"
                className="secondary"
                onClick={() => decide("discard")}
              >
                Don’t use it
              </button>
            </div>
          </div>
        )}
        <label>
          Paste or type the text
          <textarea
            ref={field}
            rows={7}
            value={draft.text}
            onChange={(e) =>
              onChange({
                text: e.target.value,
                // A new text has nothing missing. The host still has a shared
                // one, which comes again next time.
                ...(e.target.value.trim()
                  ? {}
                  : { source: "pasted", missing: "", shared: null }),
              })
            }
            aria-invalid={over > 0}
            aria-describedby={over > 0 ? limitId : undefined}
          />
        </label>
        {draft.shared?.alone && !waiting && (
          <div className="text-shared">
            <p>Another app shared this text.</p>
            <button type="button" className="secondary" onClick={discardShared}>
              Don’t use it
            </button>
          </div>
        )}
        {draft.missing && (
          <p className="text-missing" role="status">
            {draft.missing}
          </p>
        )}
        {over > 0 && (
          <p id={limitId} className="dialog-error" role="alert">
            This text is {over.toLocaleString()}{" "}
            {over === 1 ? "character" : "characters"} too long. Flare can take{" "}
            {MAX_CONTEXT_CHARS.toLocaleString()}. Remove the parts you don’t
            need.
          </p>
        )}
        <fieldset className="text-choice">
          <legend>What should Flare do?</legend>
          {textActions.map(({ action, icon: Icon, label }) => (
            <label key={action}>
              <input
                type="radio"
                name="text-action"
                value={action}
                checked={draft.action === action}
                onChange={() => onChange({ action })}
              />
              <Icon size={18} aria-hidden="true" />
              <span>{label}</span>
            </label>
          ))}
        </fieldset>
        {draft.action === "reply" && (
          <label>
            What do you want to say?
            <input
              value={draft.say}
              placeholder="Thursday works, I’ll bring the costs"
              maxLength={MAX_SAY_CHARS}
              enterKeyHint="done"
              onChange={(e) => onChange({ say: e.target.value })}
            />
          </label>
        )}
        {error && (
          <p className="dialog-error" role="alert">
            {error}
          </p>
        )}
        <p className="dialog-intro">
          {onDevice && "Your text stays on this phone. "}
          Small models make mistakes, so check the result against your text.
          {draft.action === "reply" && " Flare never sends the reply."}
        </p>
        <div className="dialog-footer">
          <button
            type="submit"
            className="primary"
            disabled={
              busy ||
              !!reading ||
              !!waiting ||
              !draft.text.trim() ||
              over > 0 ||
              (draft.action === "reply" && !draft.say.trim())
            }
          >
            {textActions.find((a) => a.action === draft.action)!.label}
            <ArrowRight size={16} aria-hidden="true" />
          </button>
          {busy && <span role="status">Flare is still writing an answer.</span>}
        </div>
      </form>
    </dialog>
  );
}
