import { normalizeEndpoint } from "../api";
import { storageKey, restore } from "../storage";
import type { Conversation, Settings } from "../types";
import {
  contractVersion,
  defaultBudget,
  desktopOnly,
  isActive,
  transition,
  validateTool,
  type ActionCheck,
  type Budget,
  type DeskHost,
  type Grant,
  type NoteDraft,
  type Runtime,
  type SaveNote,
  type Snapshot,
  type Submit,
  type Task,
  type TaskEvent,
} from "./contract";
export const hostKey = "flare-desk:host:v1";
type Stored = Snapshot & {
  events: TaskEvent[];
  tombstones: string[];
  legacyBackup?: string;
};
const bytes = (value: unknown) =>
  new TextEncoder().encode(
    typeof value === "string" ? value : JSON.stringify(value),
  ).length;
export function validateLegacy(raw: string | null) {
  if (raw === null) return restore(null);
  const value = JSON.parse(raw);
  if (!value || typeof value !== "object" || Array.isArray(value))
    throw new Error("Invalid legacy history; source retained.");
  const restored = restore(raw);
  if (
    (value.conversations !== undefined &&
      !Array.isArray(value.conversations)) ||
    restored.conversations.length !== (value.conversations?.length ?? 0)
  )
    throw new Error("Invalid legacy conversations; source retained.");
  const ids = new Set<string>();
  for (const conversation of restored.conversations) {
    if (
      !conversation.id ||
      ids.has(conversation.id) ||
      new Set(conversation.messages.map((m) => m.id)).size !==
        conversation.messages.length ||
      conversation.messages.some((m) => !m.id)
    )
      throw new Error("Duplicate or empty legacy IDs; source retained.");
    ids.add(conversation.id);
  }
  if (value.settings !== undefined) {
    if (
      !value.settings ||
      typeof value.settings.model !== "string" ||
      typeof value.settings.systemPrompt !== "string"
    )
      throw new Error("Invalid legacy settings; source retained.");
    normalizeEndpoint(value.settings.endpoint);
  }
  return restored;
}
// One service per panel/document, independent of React mount/unmount. Chrome
// cannot guarantee execution after panel unload; recovery requires explicit retry.
export class BrowserHost implements DeskHost {
  private data?: Stored;
  private controller?: AbortController;
  private fault?: string;
  constructor(
    private storage: Pick<Storage, "getItem" | "setItem" | "removeItem">,
    private runtime: Runtime,
    private budget: Budget = defaultBudget,
  ) {}
  private commit(next: Stored) {
    try {
      this.storage.setItem(hostKey, JSON.stringify(next));
      this.data = next;
    } catch {
      this.fault =
        "Your storage is full or unavailable. Recent changes cannot be saved. Repair storage and reopen the app; previous data was retained.";
      throw new Error(this.fault);
    }
  }
  async capabilities() {
    return this.runtime.capabilities;
  }
  async initialize(): Promise<Snapshot> {
    if (this.data) return this.snapshot();
    const raw = this.storage.getItem(hostKey);
    if (raw) {
      const data = JSON.parse(raw) as Stored;
      if (
        data.version !== contractVersion ||
        !Array.isArray(data.tasks) ||
        !Array.isArray(data.events) ||
        !Array.isArray(data.tombstones) ||
        typeof data.deviceId !== "string"
      )
        throw new Error("Unsupported task storage; original data retained.");
      validateLegacy(JSON.stringify(data));
      for (const task of data.tasks)
        if (isActive(task)) {
          task.state = task.needsReview
            ? "waiting-for-approval"
            : "interrupted";
          task.cancellation = "unknown-after-restart";
          task.error = task.needsReview
            ? "External action outcome is unknown. Review required."
            : "Panel reopened. Retry explicitly to start a new attempt.";
          this.event(data, task, "recovered");
        }
      this.commit(data);
    } else {
      const legacy = this.storage.getItem(storageKey);
      const restored = validateLegacy(legacy);
      this.commit({
        version: 1,
        deviceId: crypto.randomUUID(),
        ...restored,
        tasks: [],
        events: [],
        tombstones: [],
        ...(legacy !== null ? { legacyBackup: legacy } : {}),
      });
    }
    return this.snapshot();
  }
  async snapshot(): Promise<Snapshot> {
    if (this.fault) throw new Error(this.fault);
    if (!this.data) throw new Error("Task storage has not initialized.");
    // The panel has no filesystem: never any grants or approvals.
    return { ...structuredClone(this.data), grants: [], approvals: [] };
  }
  async grantFolder(_path: string): Promise<Grant> {
    throw new Error(desktopOnly);
  }
  async revokeGrant(_grantId: string): Promise<void> {
    throw new Error(desktopOnly);
  }
  async approve(_approvalId: string): Promise<void> {
    throw new Error(desktopOnly);
  }
  async deny(_approvalId: string): Promise<void> {
    throw new Error(desktopOnly);
  }
  async checkAction(): Promise<ActionCheck> {
    throw new Error(desktopOnly);
  }
  async settleAction(): Promise<void> {
    throw new Error(desktopOnly);
  }
  async noteDraft(): Promise<NoteDraft> {
    throw new Error(desktopOnly);
  }
  async saveNote(): Promise<Task> {
    throw new Error(desktopOnly);
  }
  private event(data: Stored, task: Task, kind: string) {
    task.sequence++;
    data.events.push({
      id: `${task.id}:${task.sequence}`,
      taskId: task.id,
      sequence: task.sequence,
      state: task.state,
      kind,
    });
  }
  private update(
    taskId: string,
    edit: (task: Task, conversation: Conversation) => void,
    kind: string,
  ) {
    if (this.fault) throw new Error(this.fault);
    const next = structuredClone(this.data!);
    const task = next.tasks.find((t) => t.id === taskId)!;
    edit(
      task,
      next.conversations.find((c) => c.id === task.conversationId)!,
    );
    this.event(next, task, kind);
    this.commit(next);
  }
  async submit(input: Submit): Promise<Task> {
    const data = await this.snapshot();
    const existing = data.tasks.find(
      (t) => t.idempotencyKey === input.idempotencyKey,
    );
    if (existing) return existing;
    if (this.controller || data.tasks.some(isActive))
      throw new Error("A task is already running on this device.");
    if (input.grantId) throw new Error(desktopOnly);
    normalizeEndpoint(input.settings.endpoint);
    validateLegacy(
      JSON.stringify({
        conversations: [input.conversation],
        settings: input.settings,
      }),
    );
    if (
      !input.idempotencyKey ||
      bytes(input) > this.budget.inputBytes ||
      this.budget.modelSteps !== 1 ||
      this.budget.toolCalls !== 0
    )
      throw new Error("Task exceeds the supported input or step budget.");
    if (
      data.tasks.some(
        (t) => t.conversationId === input.conversation.id && t.needsReview,
      )
    )
      throw new Error("Review the uncertain action before continuing.");
    const previous = input.retryOf
      ? data.tasks.find((t) => t.id === input.retryOf)
      : undefined;
    if (
      input.retryOf &&
      (!previous ||
        previous.conversationId !== input.conversation.id ||
        previous.needsReview ||
        !["failed", "interrupted", "cancelled"].includes(previous.state) ||
        previous.attempt >= 3 ||
        data.tasks.some((child) => child.retryOf === input.retryOf))
    )
      throw new Error(
        "This task cannot be retried; retry budget is three attempts.",
      );
    const conversation = structuredClone(input.conversation);
    if (conversation.messages.at(-1)?.role !== "user")
      throw new Error("A task must end with a user message.");
    const assistantId = crypto.randomUUID();
    conversation.messages.push({
      id: assistantId,
      role: "assistant",
      content: "",
      interrupted: true,
    });
    const task: Task = {
      version: 1,
      id: crypto.randomUUID(),
      ownerDevice: data.deviceId,
      conversationId: conversation.id,
      assistantId,
      idempotencyKey: input.idempotencyKey,
      retryOf: input.retryOf,
      attempt: (previous?.attempt ?? 0) + 1,
      state: "queued",
      stepId: crypto.randomUUID(),
      sequence: 0,
      budget: this.budget,
      cancellation: "none",
      needsReview: false,
      error: null,
      settings: input.settings,
    };
    const next = structuredClone(this.data!);
    next.conversations = [
      conversation,
      ...next.conversations.filter((c) => c.id !== conversation.id),
    ];
    next.tasks.push(task);
    this.event(next, task, "submitted");
    this.commit(next);
    const controller = new AbortController();
    this.controller = controller;
    void this.run(task.id, input, controller).catch(() => {
      this.fault =
        "Task persistence failed. Repair storage and reopen the app; previous data was retained.";
    });
    return structuredClone(task);
  }
  private async run(id: string, input: Submit, controller: AbortController) {
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      this.update(id, (t) => transition(t, "running"), "started");
      const cancelled = new Promise<never>((_, reject) => {
        controller.signal.addEventListener(
          "abort",
          () => reject(new Error("Request aborted")),
          { once: true },
        );
        timer = setTimeout(
          () => controller.abort("timeout"),
          this.budget.timeoutMs,
        );
      });
      await Promise.race([
        cancelled,
        this.runtime.generate(input, controller.signal, (event) => {
          controller.signal.throwIfAborted();
          if (event.type === "tool-request") validateTool(event.request);
          else
            this.update(
              id,
              (task, conversation) => {
                if (task.state !== "running")
                  throw new Error("Task is no longer running.");
                const m = conversation.messages.find(
                  (m) => m.id === task.assistantId,
                )!;
                if (event.type === "cut-off") {
                  m.cutOff = true;
                  return;
                }
                if (bytes(m.content + event.text) > task.budget.outputBytes)
                  throw new Error("Output budget exceeded.");
                m.content += event.text;
              },
              "output",
            );
        }),
      ]);
      controller.signal.throwIfAborted();
      this.update(
        id,
        (t, c) => {
          transition(t, "completed");
          c.messages.find((m) => m.id === t.assistantId)!.interrupted = false;
        },
        "finished",
      );
    } catch (error) {
      if (!this.fault)
        this.update(
          id,
          (t) => {
            if (controller.signal.aborted) {
              const confirmed =
                controller.signal.reason !== "timeout" &&
                this.runtime.capabilities.cancellation === "confirmed";
              if (confirmed && t.state !== "cancelling")
                transition(t, "cancelling");
              transition(t, confirmed ? "cancelled" : "interrupted");
              t.cancellation = confirmed
                ? "confirmed"
                : "client-disconnected-backend-unconfirmed";
              t.error =
                controller.signal.reason === "timeout"
                  ? "Task deadline exceeded. Backend cancellation is unconfirmed."
                  : null;
            } else {
              transition(t, "failed");
              t.error = error instanceof Error ? error.message : "Task failed.";
            }
          },
          "finished",
        );
    } finally {
      clearTimeout(timer);
      controller.abort();
      this.controller = undefined;
    }
  }
  async cancel(id: string) {
    const task = this.data?.tasks.find((t) => t.id === id);
    if (!task || !isActive(task)) return;
    this.update(
      id,
      (t) => {
        transition(t, "cancelling");
        t.cancellation = "requested";
      },
      "cancel-requested",
    );
    this.controller?.abort("user");
  }
  async saveSettings(settings: Settings) {
    normalizeEndpoint(settings.endpoint);
    this.commit({ ...structuredClone(this.data!), settings });
  }
  async deleteConversation(id: string) {
    const next = structuredClone(this.data!);
    if (next.tasks.some((t) => t.conversationId === id && isActive(t)))
      throw new Error("Stop the task before deleting its conversation.");
    const ids = next.tasks
      .filter((t) => t.conversationId === id)
      .map((t) => t.id);
    next.conversations = next.conversations.filter((c) => c.id !== id);
    next.tasks = next.tasks.filter((t) => t.conversationId !== id);
    next.events = next.events.filter((e) => !ids.includes(e.taskId));
    next.tombstones.push(id);
    delete next.legacyBackup;
    // Remove the rollback copy before deletion so failure is visible, never resurrected.
    this.storage.removeItem(storageKey);
    this.commit(next);
    return true;
  }
}
