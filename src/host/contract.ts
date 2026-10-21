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
};
export type Submit = {
  idempotencyKey: string;
  conversation: Conversation;
  settings: Settings;
  retryOf: string | null;
};
export type Capabilities = {
  version: number;
  provider: string;
  incremental: boolean;
  cancellation: "confirmed" | "client-disconnect-only";
  contextTokens: number | null;
  tools: boolean;
};
export type RuntimeEvent =
  { type: "text"; text: string } | { type: "tool-request"; request: unknown };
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
  submit(input: Submit): Promise<Task>;
  cancel(taskId: string): Promise<void>;
  saveSettings(settings: Settings): Promise<void>;
  deleteConversation(id: string): Promise<void>;
}
export function isActive(task: Task) {
  return ["queued", "running", "cancelling"].includes(task.state);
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
  "waiting-for-approval": ["cancelled"],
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
    "Unknown or unauthorized tool rejected; tools are disabled in this release.",
  );
}
