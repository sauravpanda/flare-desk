import type { Conversation, Settings } from "../types";
export const contractVersion = 1;
export type TaskState =
  | "queued"
  | "running"
  | "waiting-for-approval"
  | "cancelling"
  | "cancelled"
  | "completed"
  | "failed"
  | "interrupted";
export type Budget = {
  modelSteps: number;
  toolCalls: number;
  timeoutMs: number;
  outputBytes: number;
  inputBytes: number;
};
export const defaultBudget: Budget = {
  modelSteps: 1,
  toolCalls: 0,
  timeoutMs: 180000,
  outputBytes: 65536,
  inputBytes: 262144,
};
export type Task = {
  version: number;
  id: string;
  ownerDevice: string;
  conversationId: string;
  assistantId: string;
  idempotencyKey: string;
  retryOf: string | null;
  attempt: number;
  state: TaskState;
  stepId: string;
  sequence: number;
  budget: Budget;
  cancellation: string;
  needsReview: boolean;
  error: string | null;
  settings: Settings;
  /** The folder grant that enables tools for this task (desktop app only). */
  grantId?: string | null;
  /** It was about the user's mail, so its conversation never gets a folder. */
  mail?: boolean;
  /** Messages whose text was taken away. The host doesn't take them back. */
  cleared?: string[];
  modelStepsUsed?: number;
  toolCallsUsed?: number;
  /** A host-prepared action the user asked for ("Save as note"); no model step runs. */
  direct?: boolean;
  /** What the user said about an action whose outcome was unknown. */
  review?: { outcome: ReviewOutcome; decidedAt: number } | null;
  /** The paired phone that asked for this task; absent means this device. */
  remote?: { device: string; requestHash: string } | null;
  /** It answers a phone's message, so it gets no folder and no earlier contents. */
  limited?: boolean;
};
/** The user's answer for a write whose result was never recorded. */
export type ReviewOutcome = "saved" | "not-saved";
/** What the host finds when it looks at that write's file; it changes nothing. */
export type ActionCheck = {
  status: "matches" | "unchanged" | "different" | "missing" | "unavailable";
  message: string;
};
/** The user's request to save a finished answer as a note in the shared folder. */
export type SaveNote = {
  idempotencyKey: string;
  conversationId: string;
  messageId: string;
  grantId: string;
  path: string;
  content: string;
};
/** What the host proposes to save for an answer, for the user to edit first. */
export type NoteDraft = {
  /** The folder the note goes to: the answer's own when it read anything. */
  grantId: string;
  folder: string;
  path: string;
  content: string;
  /** The files the answer's task really read or matched, from the recorded results. */
  sources: string[];
  /** The default path already names a file in the folder. */
  exists: boolean;
  /** The answer stopped at its length limit. */
  cutOff?: boolean;
};
/** Permission to use the file tools inside one folder, on one device. */
export type Grant = {
  id: string;
  device: string;
  root: string;
  label: string;
  createdAt: number;
  revokedAt: number | null;
};
/**
 * One action the user must approve before it runs. Bound to the exact tool,
 * arguments, device and the target's current content.
 */
export type Approval = {
  id: string;
  taskId: string;
  toolCallId: string;
  device: string;
  tool: string;
  arguments: Record<string, unknown>;
  target: string;
  expectedVersion: string | null;
  binding: string;
  state: "pending" | "approved" | "applied" | "failed" | "denied" | "expired";
  createdAt: number;
  decidedAt: number | null;
  /** The paired phone that decided; absent for this device. */
  decidedBy?: { device: string; operation: string };
  /** The model proposed this note without having read any file in the folder. */
  withoutReading?: boolean;
  /** Files whose text the model had seen by then, newest first; recorded by the host. */
  readFiles?: string[];
  /** The user's latest message does not ask for a note. */
  unrequested?: boolean;
  /** "Save as note" for an answer that stopped at its length limit. */
  cutOff?: boolean;
};
export type TaskEvent = {
  id: string;
  taskId: string;
  sequence: number;
  state: TaskState;
  kind: string;
};
export type Snapshot = {
  version: number;
  deviceId: string;
  conversations: Conversation[];
  tasks: Task[];
  settings: Settings;
  grants?: Grant[];
  approvals?: Approval[];
  /** The names of the phones that wrote or decided something here, by ID. */
  phones?: Record<string, string>;
};
export type Submit = {
  idempotencyKey: string;
  conversation: Conversation;
  settings: Settings;
  retryOf: string | null;
  /** A live folder grant on this device enables the file tools. */
  grantId?: string | null;
};
export type Capabilities = {
  version: number;
  provider: string;
  incremental: boolean;
  cancellation: "confirmed" | "client-disconnect-only";
  contextTokens: number | null;
  /** About how many tokens of the user's own text fit, beside the system prompt
   * and a reply of useful length. Compare it with `textTokens` in client.ts.
   * Missing when the context isn't known. */
  inputTokens?: number;
  tools: boolean;
  /** Why `tools` is false because of the selected model (its context is too small). */
  toolsNote?: string | null;
};
export type RuntimeEvent =
  | { type: "text"; text: string }
  | { type: "tool-request"; request: unknown }
  /** The reply ended at its length limit. */
  | { type: "cut-off" };
export interface Runtime {
  capabilities: Capabilities;
  generate(
    input: Submit,
    signal: AbortSignal,
    emit: (event: RuntimeEvent) => void,
  ): Promise<void>;
}
export interface DeskHost {
  initialize(): Promise<Snapshot>;
  snapshot(): Promise<Snapshot>;
  /** What the runtime selected by the saved settings can do. */
  capabilities(): Promise<Capabilities>;
  submit(input: Submit): Promise<Task>;
  cancel(taskId: string): Promise<void>;
  saveSettings(settings: Settings): Promise<void>;
  /** Not true if parts of its text may be in the storage until a restart. */
  deleteConversation(id: string): Promise<boolean>;
  /**
   * Lets the user choose a folder and shares it with the file tools on this
   * device. Null if they cancelled.
   */
  shareFolder(): Promise<Grant | null>;
  revokeGrant(grantId: string): Promise<void>;
  /** Decides a pending action; approving resumes the task. */
  approve(approvalId: string): Promise<void>;
  deny(approvalId: string): Promise<void>;
  /** Looks at the file of an action whose outcome is unknown. */
  checkAction(taskId: string): Promise<ActionCheck>;
  /** Records whether that action was saved; never repeats it. */
  settleAction(taskId: string, outcome: ReviewOutcome): Promise<void>;
  /** "Save as note": the host drafts the note from an answer, then proposes the write. */
  noteDraft(
    conversationId: string,
    messageId: string,
    grantId: string,
  ): Promise<NoteDraft>;
  saveNote(input: SaveNote): Promise<Task>;
}
export function isActive(task: Task) {
  return ["queued", "running", "cancelling"].includes(task.state);
}
/** Paused on a proposed action the user has not decided yet. */
export function isWaiting(task: Task) {
  return task.state === "waiting-for-approval" && !task.needsReview;
}
const transitions: Record<TaskState, TaskState[]> = {
  queued: ["running", "interrupted", "cancelling"],
  running: [
    "completed",
    "failed",
    "cancelling",
    "interrupted",
    "waiting-for-approval",
  ],
  // Approved: the worker resumes. Denied or stopped: cancelled.
  "waiting-for-approval": ["running", "cancelled"],
  cancelling: ["cancelled", "interrupted"],
  cancelled: [],
  completed: [],
  failed: [],
  interrupted: [],
};
export function transition(task: Task, next: TaskState) {
  if (!transitions[task.state].includes(next))
    throw new Error(`Illegal task transition: ${task.state} -> ${next}`);
  task.state = next;
}
export function validateTool(request: unknown): never {
  const r = request as { name?: unknown; arguments?: unknown } | null;
  if (
    !r ||
    typeof r.name !== "string" ||
    !r.arguments ||
    typeof r.arguments !== "object" ||
    Array.isArray(r.arguments)
  )
    throw new Error("Malformed tool request rejected; no action was executed.");
  throw new Error(
    "Unknown or unauthorized tool rejected; tools are disabled in the browser panel.",
  );
}
export const desktopOnly =
  "Folder tools are available in the Flare Desk app, not in the browser panel.";
