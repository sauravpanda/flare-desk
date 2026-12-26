import { useEffect, useState } from "react";
import { AlertTriangle, Check, X } from "lucide-react";
import { decision } from "./MessageList";
import { desk } from "./host/client";
import type {
  ActionCheck,
  Approval,
  ReviewOutcome,
  Task,
} from "./host/contract";

const when = (time: number) =>
  new Date(time).toLocaleString(undefined, {
    dateStyle: "medium",
    timeStyle: "short",
  });

/**
 * A write that was approved, but whose result is unknown: the app stopped, or
 * the write took too long. Says what was attempted and what the host finds in the folder
 * now; only the user says whether it was saved. Nothing is written from here.
 */
export function ReviewCard({
  task,
  approval,
  phones,
  folder,
  sharedFolders,
  busy,
  onSettle,
  onLater,
}: {
  task: Task;
  /** What was approved; missing only in damaged records. */
  approval?: Approval;
  /** The names of paired phones, by ID. */
  phones?: Record<string, string>;
  folder: string;
  /** Changes when a folder is shared or not, which changes what can be checked. */
  sharedFolders: string;
  busy: boolean;
  onSettle: (outcome: ReviewOutcome) => void;
  onLater: () => void;
}) {
  const [check, setCheck] = useState<ActionCheck | null>(null);
  const [checks, setChecks] = useState(0);
  useEffect(() => {
    let live = true;
    setCheck(null);
    desk
      .checkAction(task.id)
      .then((found) => live && setCheck(found))
      .catch(
        (e) =>
          live &&
          setCheck({
            status: "unavailable",
            message: e instanceof Error ? e.message : String(e),
          }),
      );
    return () => {
      live = false;
    };
  }, [task.id, sharedFolders, checks]);
  const content = approval?.arguments.content;
  return (
    <section className="approval-card" aria-label="Was this note saved?">
      <div className="review-heading">
        <AlertTriangle size={16} aria-hidden="true" />
        <div>
          <strong>Was this note saved?</strong>
          <small>
            Flare Desk could not confirm the result.
            {approval && (
              <>
                {" "}
                {approval.decidedBy
                  ? decision(approval, phones)
                  : "You approved"}
                : {approval.expectedVersion ? "replace" : "create"}{" "}
                {approval.target} in {folder}
                {approval.decidedAt ? `, ${when(approval.decidedAt)}` : ""}.
              </>
            )}
          </small>
        </div>
      </div>
      <div className="review-check">
        <p role="status">{check?.message ?? "Checking the file…"}</p>
        <button
          type="button"
          disabled={!check}
          onClick={() => setChecks((n) => n + 1)}
        >
          Check again
        </button>
      </div>
      {typeof content === "string" && (
        <details className="review-text">
          <summary>Show the text you approved</summary>
          <pre>{content}</pre>
        </details>
      )}
      <p className="review-hint">
        This conversation can continue once you choose. Neither choice writes
        anything. You can also delete the conversation; that leaves the file as
        it is.
      </p>
      <div className="approval-actions">
        <button
          type="button"
          className="deny"
          disabled={busy}
          onClick={() => onSettle("saved")}
        >
          <Check size={14} aria-hidden="true" /> It was saved
        </button>
        <button
          type="button"
          className="deny"
          disabled={busy}
          onClick={() => onSettle("not-saved")}
        >
          <X size={14} aria-hidden="true" /> It was not saved
        </button>
        <button type="button" className="review-later" onClick={onLater}>
          Decide later
        </button>
      </div>
    </section>
  );
}
