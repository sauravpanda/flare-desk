import { AlertTriangle, Check, FilePen, Wrench, X } from "lucide-react";
import type { Approval } from "./host/contract";
import type { Message, ToolCall } from "./types";

const text = (value: unknown) => (typeof value === "string" ? value : "");

/** A short, human line for what a call does, from its validated arguments. */
export function describeCall(call: ToolCall): string {
  const path = text(call.arguments.path) || ".";
  switch (call.name) {
    case "list_files":
      return `List ${path}`;
    case "search_files":
      return `Search “${text(call.arguments.query)}” in ${path}`;
    case "read_file":
      return `Read ${path}`;
    case "write_note":
      return `Propose note ${path}`;
    case "":
      return "Unreadable tool call";
    default:
      return `Call ${call.name}`;
  }
}

/** The calls an assistant message made, listed under its text. */
export function ToolCalls({ calls }: { calls: ToolCall[] }) {
  return (
    <ul className="tool-calls" aria-label="Tool calls">
      {calls.map((call) => (
        <li key={call.id}>
          <Wrench size={12} aria-hidden="true" />
          <span>{describeCall(call)}</span>
        </li>
      ))}
    </ul>
  );
}

/**
 * A note the host wrote to the model (a user turn to the model, not the
 * user's words): the nudge to make the call it described.
 */
export function HostNote({ message }: { message: Message }) {
  return (
    <p className="host-note" aria-label="Note from Flare Desk">
      <Wrench size={12} aria-hidden="true" />
      <span>{message.content}</span>
    </p>
  );
}

/** One tool result: a collapsed row that expands to the full, bounded output. */
export function ToolResult({ message }: { message: Message }) {
  const name = message.name || "tool";
  return (
    <details
      className={`tool-result ${message.isError ? "is-error" : ""}`}
      aria-label={`${name} result`}
    >
      <summary>
        {message.isError ? (
          <AlertTriangle size={13} aria-hidden="true" />
        ) : (
          <Check size={13} aria-hidden="true" />
        )}
        <span className="tool-result-name">{name}</span>
        <span className="tool-result-brief">
          {/* A write's result is one line that says what happened. */}
          {message.isError || name === "write_note"
            ? message.content
            : "Result"}
        </span>
      </summary>
      <pre>{message.content}</pre>
    </details>
  );
}

/** "a.md", "a.md and b.md", "a.md, b.md, c.md and 2 more files". */
export function fileList(files: string[], shown = 3) {
  const names = files.slice(0, shown);
  const more = files.length - names.length;
  if (more) names.push(`${more} more ${more === 1 ? "file" : "files"}`);
  return names.length < 2
    ? names.join("")
    : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;
}

/** For a note made from an answer that stopped at its length limit. */
export const cutOffWarning =
  "This answer reached its length limit, so the note may be incomplete.";

/**
 * A proposed write, shown exactly as it will be applied: the target, whether it
 * creates or replaces the file, and the complete content. The approval binds to
 * this content; a changed file fails the write instead of being overwritten.
 */
export function ApprovalCard({
  approval,
  folder,
  busy,
  onApprove,
  onDeny,
}: {
  approval: Approval;
  folder: string;
  busy: boolean;
  onApprove: () => void;
  onDeny: () => void;
}) {
  const content = text(approval.arguments.content);
  return (
    <section className="approval-card" aria-label="Action needs your approval">
      <header>
        <FilePen size={16} aria-hidden="true" />
        <div>
          <strong>
            {approval.expectedVersion ? "Replace" : "Create"} {approval.target}
          </strong>
          <small>
            in {folder} · {new TextEncoder().encode(content).length} bytes
            {approval.expectedVersion
              ? " · replaces the current file; it fails if the file changes first"
              : ""}
          </small>
        </div>
      </header>
      {approval.unrequested && (
        <p className="approval-warning">
          <AlertTriangle size={13} aria-hidden="true" />
          <span>
            Your last message doesn't clearly ask for a note. Deny it if you
            don't want it.
          </span>
        </p>
      )}
      {!!approval.readFiles?.length && (
        <p className="approval-source">
          Written after reading {fileList(approval.readFiles)}.
        </p>
      )}
      {approval.withoutReading && (
        <p className="approval-warning">
          <AlertTriangle size={13} aria-hidden="true" />
          <span>
            Written without reading any file in the folder: check its facts.
          </span>
        </p>
      )}
      {approval.cutOff && (
        <p className="approval-warning">
          <AlertTriangle size={13} aria-hidden="true" />
          <span>{cutOffWarning}</span>
        </p>
      )}
      <pre>{content}</pre>
      <div className="approval-actions">
        <button
          type="button"
          className="approve"
          disabled={busy}
          onClick={onApprove}
        >
          <Check size={14} aria-hidden="true" /> Approve and write
        </button>
        <button type="button" className="deny" disabled={busy} onClick={onDeny}>
          <X size={14} aria-hidden="true" /> Deny
        </button>
      </div>
    </section>
  );
}
