import { useEffect, useRef, useState } from "react";
import { AlertTriangle, FilePen } from "lucide-react";
import { cutOffWarning } from "./ToolActivity";
import type { NoteDraft } from "./host/contract";

/**
 * "Save as note": the host drafted the note from a finished answer and the
 * files its task really read; the user names the file and edits the text
 * here, then approves the write on the usual card. Nothing is written yet.
 */
export function SaveNoteDialog({
  draft,
  error,
  busy,
  onCancel,
  onSave,
}: {
  draft: NoteDraft;
  /** Why the last attempt was refused; the user's edits stay. */
  error: string;
  busy: boolean;
  onCancel: () => void;
  onSave: (path: string, content: string) => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [path, setPath] = useState(draft.path);
  const [content, setContent] = useState(draft.content);
  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  const replaces = draft.exists && path.trim() === draft.path;
  return (
    <dialog
      ref={dialog}
      className="save-note"
      aria-label="Save as note"
      onCancel={onCancel}
      onClick={(e) => {
        if (e.target === dialog.current) onCancel();
      }}
    >
      <form
        onSubmit={(e) => {
          e.preventDefault();
          onSave(path.trim(), content);
        }}
      >
        <div className="dialog-heading">
          <FilePen size={18} aria-hidden="true" />
          <h2>Save as note</h2>
        </div>
        <p className="dialog-intro">
          A file in {draft.folder} with this answer and the files it was read
          from. Nothing is written until you approve it on the next card.
        </p>
        <label>
          File name
          <input
            value={path}
            onChange={(e) => setPath(e.target.value)}
            spellCheck={false}
            required
          />
        </label>
        {replaces && (
          <p className="approval-warning" role="note">
            <AlertTriangle size={13} aria-hidden="true" />
            <span>A file with this name exists; saving replaces it.</span>
          </p>
        )}
        {draft.cutOff && (
          <p className="approval-warning" role="note">
            <AlertTriangle size={13} aria-hidden="true" />
            <span>{cutOffWarning}</span>
          </p>
        )}
        <label>
          Note
          <textarea
            value={content}
            onChange={(e) => setContent(e.target.value)}
            rows={10}
            spellCheck={false}
          />
        </label>
        {error && (
          <p className="dialog-error" role="alert">
            {error}
          </p>
        )}
        <div className="dialog-footer">
          <span>
            {draft.sources.length
              ? `Read for this answer: ${draft.sources.join(", ")}`
              : "No file in the folder was read for this answer."}
          </span>
          <button type="button" className="secondary" onClick={onCancel}>
            Cancel
          </button>
          <button
            type="submit"
            className="primary"
            disabled={busy || !path.trim() || !content.trim()}
          >
            Review and save
          </button>
        </div>
      </form>
    </dialog>
  );
}
