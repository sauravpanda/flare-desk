import { test, expect, type Locator, type Page } from "@playwright/test";

const root = "/Users/test/Garden";
const answer = "The plan opens Saturday (plan.md).";
const note = "# Opening day\n\n<b>Saturday</b>, bring gloves. Source: plan.md";
const denied = "The user denied this action; nothing was written.";
const changed =
  '"summary.md" changed after it was approved. Nothing was written; propose the note again.';

/**
 * Stands in for the app's Rust host. It lives outside the page, so its state
 * survives a reload like the real one, and it keeps the host's rules: a live
 * grant is needed to submit with tools, and an approval is decided once.
 * Results use the wording of `src-tauri/src/{host,tools}.rs`.
 */
class FakeHost {
  calls: { command: string; args: any }[] = [];
  /** What the folder picker returns; `null` means the user cancelled it. */
  picked: string | null = root;
  failing: Record<string, string> = {};
  /** The note's current version when proposed; `null` creates a new file. */
  existing: string | null = null;
  changesAfterApproval = false;
  /** The model proposed the note without reading any file (the card says so). */
  withoutReading = false;
  /** What the host recorded about a proposed note. */
  readFiles: string[] = [];
  unrequested = false;
  /** The answer stopped at its length limit. */
  cutOff = false;
  /** A file the user named, when the host saw the task read nothing. */
  unreadFile: string | undefined;
  /** A file the app opens itself, and only in part, before the model answers. */
  openedFile: string | undefined;
  /** A file whose text the host kept from the question before. */
  keptFile: string | undefined;
  /** The model narrated a call, was nudged, and the task then failed. */
  nudgedFailure = false;
  /** With a grant, the model reads plan.md and answers; nothing is proposed. */
  answersPlainly = false;
  /** The host refuses the next save with this message. */
  rejectSave: string | null = null;
  /** What the host finds when it looks at an uncertain write's file. */
  check = {
    status: "matches",
    message: "summary.md is in Garden and matches the text you approved.",
  };
  snapshot: any = {
    version: 1,
    deviceId: "desktop",
    conversations: [],
    tasks: [],
    grants: [],
    approvals: [],
    settings: {
      endpoint: "http://127.0.0.1:8080",
      model: "flare-local",
      systemPrompt: "Helpful",
    },
  };

  async attach(page: Page) {
    await page.route("http://127.0.0.1:8080/v1/models", (route) =>
      route.fulfill({ json: { data: [{ id: "flare-local" }] } }),
    );
    await page.exposeFunction("nativeCommand", (command: string, args: any) =>
      this.handle(command, args ?? {}),
    );
    await page.addInitScript(() => {
      Object.assign(window, {
        isTauri: true,
        __TAURI_INTERNALS__: {
          invoke: (command: string, args: unknown) =>
            (window as any).nativeCommand(command, args),
        },
      });
    });
    await page.goto("/");
  }
  sent(command: string) {
    return this.calls.filter((c) => c.command === command).map((c) => c.args);
  }
  get task() {
    return this.snapshot.tasks.at(-1);
  }
  private get messages(): any[] {
    return this.snapshot.conversations[0].messages;
  }
  /** While this waits, the folder picker is open. */
  open: Promise<void> = Promise.resolve();
  private handle(command: string, args: any): any {
    if (command === "desk_initialize" || command === "desk_snapshot")
      return this.snapshot;
    this.calls.push({ command, args });
    if (this.failing[command]) throw this.failing[command];
    switch (command) {
      case "desk_share_folder": {
        if (!this.picked) return null;
        const share = () => {
          const grant = {
            id: `grant-${this.snapshot.grants.length + 1}`,
            device: "desktop",
            root: this.picked,
            label: this.picked!.split("/").pop(),
            createdAt: 1,
            revokedAt: null,
          };
          this.snapshot.grants.push(grant);
          return grant;
        };
        return this.open.then(share);
      }
      case "desk_revoke_grant":
        this.snapshot.grants.find((g: any) => g.id === args.grantId).revokedAt =
          2;
        return;
      case "desk_submit":
        return this.submit(args.input);
      case "desk_approve":
      case "desk_deny":
        return this.decide(command === "desk_approve", args.approvalId);
      case "desk_check_action":
        return this.check;
      case "desk_delete":
        this.snapshot.conversations = [];
        this.snapshot.tasks = [];
        this.snapshot.approvals = [];
        return;
      case "desk_settle_action":
        return this.settle(args.outcome);
      case "desk_note_draft":
        return {
          grantId: "grant-1",
          folder: "Garden",
          path: "summarize-the-plan.md",
          content: `${answer}\n\nSources:\n- plan.md\n`,
          sources: ["plan.md"],
          exists: this.existing !== null,
          ...(this.cutOff ? { cutOff: true } : {}),
        };
      case "desk_save_note":
        return this.saveNote(args.input);
      // The app on an iPhone asks for text that other apps shared.
      case "capture_shared":
        return null;
      default:
        throw new Error(`Unexpected command: ${command}`);
    }
  }
  /** The host's own task for "Save as note": waits for approval, no model. */
  private saveNote(input: any) {
    if (this.rejectSave) throw this.rejectSave;
    const n = this.snapshot.tasks.length + 1;
    const task = {
      id: `task-${n}`,
      ownerDevice: "desktop",
      conversationId: input.conversationId,
      state: "waiting-for-approval",
      attempt: 1,
      error: null,
      cancellation: "none",
      needsReview: false,
      grantId: input.grantId,
      budget: { toolCalls: 8 },
      toolCallsUsed: 1,
      direct: true,
    };
    this.snapshot.tasks.push(task);
    this.messages.push({
      id: `save-${n}`,
      role: "assistant",
      name: "host",
      content: `Save this answer as a note: ${input.path}`,
      toolCalls: [
        {
          id: "write",
          name: "write_note",
          arguments: { path: input.path, content: input.content },
        },
      ],
    });
    this.snapshot.approvals.push({
      id: `approval-${n}`,
      taskId: task.id,
      toolCallId: "write",
      device: "desktop",
      tool: "write_note",
      arguments: { path: input.path, content: input.content },
      target: input.path,
      expectedVersion: this.existing,
      binding: "binding",
      state: "pending",
      createdAt: 1,
      decidedAt: null,
      ...(this.cutOff ? { cutOff: true } : {}),
    });
    return task;
  }
  private submit(input: any) {
    const grant = this.snapshot.grants.find((g: any) => g.id === input.grantId);
    if (input.grantId && (!grant || grant.revokedAt))
      throw "The folder grant was revoked.";
    const n = this.snapshot.tasks.length + 1;
    if (grant && this.answersPlainly) {
      const task = {
        id: `task-${n}`,
        ownerDevice: "desktop",
        conversationId: input.conversation.id,
        state: "completed",
        attempt: 1,
        error: null,
        cancellation: "none",
        needsReview: false,
        grantId: input.grantId,
        budget: { toolCalls: 8 },
        toolCallsUsed: 1,
      };
      this.snapshot.tasks.push(task);
      this.snapshot.conversations = [
        {
          ...input.conversation,
          messages: [
            ...input.conversation.messages,
            {
              id: `reply-${n}`,
              role: "assistant",
              content: "",
              toolCalls: [
                {
                  id: "read",
                  name: "read_file",
                  arguments: { path: "plan.md" },
                },
              ],
            },
            {
              id: `read-result-${n}`,
              role: "tool",
              name: "read_file",
              toolCallId: "read",
              content: "plan.md (15 bytes):\nOpens Saturday.",
              sources: ["plan.md"],
            },
            { id: `answer-${n}`, role: "assistant", content: answer },
          ],
        },
      ];
      return task;
    }
    if (grant && this.nudgedFailure) {
      const task = {
        id: `task-${n}`,
        ownerDevice: "desktop",
        conversationId: input.conversation.id,
        state: "failed",
        attempt: 1,
        error:
          "The conversation does not fit the on-device model's 2048-token context.",
        cancellation: "none",
        needsReview: false,
        grantId: input.grantId,
        budget: { toolCalls: 8 },
        toolCallsUsed: 1,
        nudged: true,
      };
      this.snapshot.tasks.push(task);
      this.snapshot.conversations = [
        {
          ...input.conversation,
          messages: [
            ...input.conversation.messages,
            {
              id: `narration-${n}`,
              role: "assistant",
              content: "Let me read the file.",
            },
            {
              id: `nudge-${n}`,
              role: "user",
              name: "host",
              content:
                "You described using a tool but made no call. If you need it, reply with only its <tool_call> block now; otherwise answer the user from the tool results above.",
            },
            {
              id: `reply-${n}`,
              role: "assistant",
              content: "",
              interrupted: true,
            },
          ],
        },
      ];
      return task;
    }
    const proposes =
      grant && !this.unreadFile && !this.openedFile && !this.keptFile;
    const task = {
      id: `task-${n}`,
      ownerDevice: "desktop",
      conversationId: input.conversation.id,
      state: proposes ? "waiting-for-approval" : "completed",
      attempt: 1,
      error: null,
      cancellation: "none",
      needsReview: false,
      grantId: input.grantId,
      budget: { toolCalls: 8 },
      toolCallsUsed: proposes ? 2 : 0,
    };
    this.snapshot.tasks.push(task);
    const reply = { id: `reply-${n}`, role: "assistant", content: "" };
    this.snapshot.conversations = [
      {
        ...input.conversation,
        messages: [
          ...input.conversation.messages,
          ...(proposes
            ? [
                {
                  ...reply,
                  toolCalls: [
                    {
                      id: "read",
                      name: "read_file",
                      arguments: { path: "plan.md" },
                    },
                  ],
                },
                {
                  id: "read-result",
                  role: "tool",
                  name: "read_file",
                  toolCallId: "read",
                  content: '{"path":"plan.md","text":"Opens Saturday."}',
                },
                {
                  id: "proposal",
                  role: "assistant",
                  content: "",
                  toolCalls: [
                    {
                      id: "write",
                      name: "write_note",
                      arguments: { path: "summary.md", content: note },
                    },
                  ],
                },
              ]
            : [
                ...(this.keptFile
                  ? [
                      {
                        id: "kept",
                        role: "assistant",
                        name: "host",
                        content: `The model still has the text of ${this.keptFile} from your last question. For this answer it can't open or write any file.`,
                        sources: [this.keptFile],
                      },
                    ]
                  : []),
                ...(this.openedFile
                  ? [
                      {
                        id: "opened",
                        role: "assistant",
                        name: "host",
                        content: `Flare Desk read ${this.openedFile}, because your message names it. For this answer the model can't open or write any file.`,
                        toolCalls: [
                          {
                            id: "open",
                            name: "read_file",
                            arguments: { path: this.openedFile },
                          },
                        ],
                      },
                      {
                        id: "opened-result",
                        role: "tool",
                        name: "read_file",
                        toolCallId: "open",
                        content: "Opens Saturday.",
                        sources: [this.openedFile],
                      },
                    ]
                  : []),
                {
                  ...reply,
                  ...(this.openedFile ? { partlyRead: this.openedFile } : {}),
                  content: grant
                    ? "Probably about opening day."
                    : "Answered without the folder.",
                  ...(grant ? { unreadFile: this.unreadFile } : {}),
                },
              ]),
        ],
      },
    ];
    if (proposes)
      this.snapshot.approvals.push({
        id: `approval-${n}`,
        taskId: task.id,
        toolCallId: "write",
        device: "desktop",
        tool: "write_note",
        arguments: { path: "summary.md", content: note },
        target: "summary.md",
        expectedVersion: this.existing,
        binding: "binding",
        state: "pending",
        createdAt: 1,
        decidedAt: null,
        ...(this.withoutReading ? { withoutReading: true } : {}),
        ...(this.readFiles.length ? { readFiles: this.readFiles } : {}),
        ...(this.unrequested ? { unrequested: true } : {}),
      });
    return task;
  }
  private settle(outcome: "saved" | "not-saved") {
    const saved = outcome === "saved";
    const approval = this.snapshot.approvals.at(-1);
    approval.state = saved ? "applied" : "failed";
    Object.assign(this.task, {
      state: saved ? "completed" : "interrupted",
      needsReview: false,
      error: null,
      review: { outcome, decidedAt: 2 },
    });
    this.messages.push({
      id: "review-result",
      role: "tool",
      name: "write_note",
      toolCallId: "write",
      isError: !saved,
      content: `Flare Desk could not confirm this write. The user says ${approval.target} was ${saved ? "" : "not "}saved.`,
    });
  }
  /** A paired phone answers, and the page hears of it as of any change. */
  decidesOnPhone(approve: boolean) {
    const approval = this.snapshot.approvals.at(-1);
    this.decide(approve, approval.id);
    approval.decidedAt = 2;
    approval.decidedBy = { device: "phone-1", operation: "op-1" };
  }
  private decide(approve: boolean, id: string) {
    const approval = this.snapshot.approvals.find((a: any) => a.id === id);
    if (approval.state !== "pending") throw "This action was already decided.";
    const failed = !approve || this.changesAfterApproval;
    approval.state = !approve ? "denied" : failed ? "failed" : "applied";
    this.task.state = approve ? "completed" : "cancelled";
    this.messages.push({
      id: "write-result",
      role: "tool",
      name: "write_note",
      toolCallId: "write",
      isError: failed,
      written: !failed,
      content: !approve
        ? denied
        : failed
          ? changed
          : `Wrote ${approval.target} (${Buffer.byteLength(approval.arguments.content)} bytes).`,
    });
    // The host's own task ends with the write; a model task gets its reply.
    if (approve && !this.task.direct)
      this.messages.push({
        id: "done",
        role: "assistant",
        content: failed ? "The note was not saved." : "Saved summary.md.",
      });
  }
}

const noWrite = "No file was written in this task.";
const card = (page: Page) =>
  page.getByRole("region", { name: "Action needs your approval" });
const composer = (page: Page) =>
  page.getByRole("textbox", { name: "Message Flare" });

async function shareFolder(page: Page) {
  await page.getByRole("button", { name: "Share folder" }).click();
  await expect(
    page.getByRole("button", { name: "Stop sharing Garden" }),
  ).toBeVisible();
}
async function ask(page: Page, text: string) {
  await composer(page).fill(text);
  await page.getByRole("button", { name: "Send message" }).click();
}

async function openSettings(page: Page) {
  await page.getByRole("button", { name: "Settings v0.1" }).click();
  return page.getByRole("dialog");
}

/** Distance from a box's left edge to its title's, in pixels. */
async function titleOffset(box: Locator, title: Locator) {
  return (await title.boundingBox())!.x - (await box.boundingBox())!.x;
}
/** 1200x820 is the app's default window; 600 is its smallest height. */
const windows = [820, 600].flatMap((height) =>
  (["light", "dark"] as const).map((colorScheme) => ({ height, colorScheme })),
);

let host: FakeHost;
test.beforeEach(() => {
  host = new FakeHost();
});

test.describe("sharing a folder", () => {
  test("sends the grant with a message until sharing stops", async ({
    page,
  }) => {
    await host.attach(page);
    await shareFolder(page);
    // The host lets the user choose it. The page names no folder.
    expect(host.sent("desk_share_folder")).toEqual([{}]);
    await expect(page.getByTitle(root)).toHaveText("Garden");
    await expect(composer(page)).toHaveAttribute(
      "placeholder",
      "Ask about the files in Garden…",
    );

    await ask(page, "When do we open?");
    await card(page).getByRole("button", { name: "Deny" }).click();
    await expect(card(page)).toHaveCount(0);

    await page.getByRole("button", { name: "Stop sharing Garden" }).click();
    await expect(
      page.getByRole("button", { name: "Share folder" }),
    ).toBeVisible();
    expect(host.sent("desk_revoke_grant")).toEqual([{ grantId: "grant-1" }]);

    await ask(page, "And now?");
    await expect(page.getByText("Answered without the folder.")).toBeVisible();
    expect(host.sent("desk_submit").map((a) => a.input.grantId)).toEqual([
      "grant-1",
      null,
    ]);
  });

  test("can't be asked for twice while the picker is open", async ({
    page,
  }) => {
    let close = () => {};
    host.open = new Promise((resolve) => (close = resolve));
    await host.attach(page);
    const share = page.getByRole("button", { name: "Share folder" });
    await share.dblclick();
    await expect(share).toBeDisabled();
    expect(host.sent("desk_share_folder")).toHaveLength(1);
    close();
    await expect(
      page.getByRole("button", { name: "Stop sharing Garden" }),
    ).toBeVisible();
    await expect(page.getByRole("alert")).toHaveCount(0);
  });

  test("shares nothing when the picker is cancelled", async ({ page }) => {
    host.picked = null;
    await host.attach(page);
    await page.getByRole("button", { name: "Share folder" }).click();
    await expect.poll(() => host.sent("desk_share_folder").length).toBe(1);
    await expect(
      page.getByRole("button", { name: "Share folder" }),
    ).toBeEnabled();
    expect(host.snapshot.grants).toEqual([]);
    await expect(page.getByRole("alert")).toHaveCount(0);
  });

  test("explains a folder that can't be shared", async ({ page }) => {
    const reason = "Share a specific folder, not the whole disk.";
    host.picked = "/";
    host.failing.desk_share_folder = reason;
    await host.attach(page);
    await page.getByRole("button", { name: "Share folder" }).click();
    await expect(page.getByRole("alert")).toContainText(reason);
    await expect(
      page.getByRole("button", { name: "Share folder" }),
    ).toBeVisible();
  });

  test("a sharing error never offers to resend the last message", async ({
    page,
  }) => {
    await host.attach(page);
    await ask(page, "Hello");
    await expect(page.getByText("Answered without the folder.")).toBeVisible();
    host.failing.desk_share_folder = "Choose a folder on this device.";
    await page.getByRole("button", { name: "Share folder" }).click();
    await expect(page.getByRole("alert")).toContainText("Choose a folder");
    await expect(page.getByRole("button", { name: "Retry" })).toHaveCount(0);
    await page.getByRole("button", { name: "Dismiss" }).click();
    await expect(page.getByRole("alert")).toHaveCount(0);
    expect(host.sent("desk_submit")).toHaveLength(1);
  });

  test("dismissing a sharing error brings back the failed reply's Retry", async ({
    page,
  }) => {
    await host.attach(page);
    await ask(page, "Hello");
    await expect(page.getByText("Answered without the folder.")).toBeVisible();
    Object.assign(host.task, { state: "failed", error: "Flare stopped." });
    host.failing.desk_share_folder = "Choose a folder on this device.";
    await page.getByRole("button", { name: "Share folder" }).click();
    await expect(page.getByRole("alert")).toContainText("Choose a folder");
    await expect(page.getByRole("button", { name: "Retry" })).toHaveCount(0);
    await page.getByRole("button", { name: "Dismiss" }).click();
    await expect(page.getByRole("alert")).toContainText("Flare stopped.");
    await page.getByRole("button", { name: "Retry" }).click();
    await expect.poll(() => host.sent("desk_submit").length).toBe(2);
    expect(host.sent("desk_submit")[1].input.retryOf).toBe("task-1");
  });

  test("Retry sends the message that failed to send, not the one before", async ({
    page,
  }) => {
    await host.attach(page);
    await ask(page, "First");
    await expect(page.getByText("Answered without the folder.")).toBeVisible();
    host.failing.desk_submit = "Task storage is full.";
    await ask(page, "Second");
    await expect(page.getByRole("alert")).toContainText("storage is full");
    host.failing = {};
    await page.getByRole("button", { name: "Retry" }).click();
    await expect.poll(() => host.sent("desk_submit").length).toBe(3);
    const { conversation, retryOf } = host.sent("desk_submit")[2].input;
    expect(conversation.messages.at(-1).content).toBe("Second");
    expect(retryOf).toBeNull();
  });

  test("Retry after a nudged failure restarts from the question, not the host's note", async ({
    page,
  }) => {
    await host.attach(page);
    await shareFolder(page);
    host.nudgedFailure = true;
    await ask(page, "What does inbox.md say?");
    await expect(page.getByRole("alert")).toContainText("2048-token context");
    // The host's note reads as a note, never as something the user said.
    const note = page.getByLabel("Note from Flare Desk");
    await expect(note).toContainText("made no call");
    await expect(page.getByText("You", { exact: true })).toHaveCount(1);
    host.nudgedFailure = false;
    await page.getByRole("button", { name: "Retry" }).click();
    await expect.poll(() => host.sent("desk_submit").length).toBe(2);
    const { conversation, retryOf } = host.sent("desk_submit")[1].input;
    expect(retryOf).toBe("task-1");
    expect(
      conversation.messages.map((m: any) => [m.role, m.name ?? ""]),
    ).toEqual([["user", ""]]);
    expect(conversation.messages[0].content).toBe("What does inbox.md say?");
  });

  for (const [approve, text] of [
    [true, "Approved on Alex's iPhone"],
    [false, "Denied on Alex's iPhone"],
  ] as const)
    test(`says who decided about a note: ${text}`, async ({ page }) => {
      host.snapshot.phones = { "phone-1": "Alex's iPhone" };
      await host.attach(page);
      await shareFolder(page);
      await ask(page, "Summarize the plan");
      await expect(card(page)).toBeVisible();
      const by = page.getByText(/^(Approved|Denied) on /);
      await expect(by).toHaveCount(0);
      host.decidesOnPhone(approve);
      await expect(by).toHaveText([text]);
      await expect(card(page)).toHaveCount(0);
    });
  test("says that retrying a phone's message doesn't use the folder", async ({
    page,
  }) => {
    const asked = (id: string, phone?: string) => ({
      id,
      role: "user",
      content: `Question ${id}`,
      ...(phone === undefined ? {} : { phone }),
    });
    host.snapshot.conversations = [
      {
        id: "from-phone",
        title: "From the phone",
        updatedAt: 1,
        messages: [
          asked("one", "phone-1"),
          { id: "two", role: "assistant", content: "An answer." },
          asked("three", ""),
          { id: "four", role: "assistant", content: "Another." },
          asked("five"),
        ],
      },
    ];
    host.snapshot.phones = { "phone-1": "Alex's iPhone" };
    await host.attach(page);
    await page
      .getByRole("button", { name: "From the phone", exact: true })
      .click();
    const rule = "Retrying it doesn’t use your files. To use them, ask here.";
    await expect(page.getByText(/^Sent from /)).toHaveText([
      `Sent from Alex's iPhone. ${rule}`,
      // Imported: a phone wrote it, but which is not known here.
      `Sent from a phone. ${rule}`,
    ]);
    // Only what was typed here is the user's.
    await expect(page.locator(".message.user .message-name")).toHaveText([
      "Alex's iPhone",
      "A phone",
      "You",
    ]);
  });
  test("a phone's message doesn't take the folder from the next question", async ({
    page,
  }) => {
    host.answersPlainly = true;
    await host.attach(page);
    await shareFolder(page);
    await ask(page, "What opens?");
    await expect(page.getByText(answer).first()).toBeVisible();
    // A phone goes on in this conversation, and that is retried here.
    const [conversation] = host.snapshot.conversations;
    const last = host.snapshot.tasks.at(-1);
    for (const origin of [
      { remote: { device: "phone-1", requestHash: "x" }, limited: true },
      { limited: true },
    ])
      host.snapshot.tasks.push({
        ...last,
        ...origin,
        id: `phone-${host.snapshot.tasks.length}`,
        grantId: null,
      });
    // A reload forgets what was picked, so only the tasks can say.
    await page.reload();
    await page
      .getByRole("button", { name: conversation.title, exact: true })
      .click();
    await ask(page, "And when?");
    await expect.poll(() => host.sent("desk_submit").length).toBe(2);
    expect(host.sent("desk_submit")[1].input.grantId).toBe(last.grantId);
  });
  test("still shows the folder as shared when stopping fails", async ({
    page,
  }) => {
    host.failing.desk_revoke_grant = "Task storage is full.";
    await host.attach(page);
    await shareFolder(page);
    await page.getByRole("button", { name: "Stop sharing Garden" }).click();
    await expect(page.getByRole("alert")).toContainText(
      "Task storage is full.",
    );
    await expect(
      page.getByRole("button", { name: "Stop sharing Garden" }),
    ).toBeVisible();
    await expect(page.getByRole("button", { name: "Retry" })).toHaveCount(0);
  });
});

test.describe("shared folders in Settings", () => {
  test("lists a folder a new conversation left behind, until it is stopped", async ({
    page,
  }) => {
    await host.attach(page);
    await shareFolder(page);
    host.picked = "/Users/test/Taxes";
    await page.getByRole("button", { name: /New conversation/ }).click();
    await page.getByRole("button", { name: "Share folder" }).click();
    await expect(page.getByTitle("/Users/test/Taxes")).toBeVisible();
    // The keyboard shortcut starts a new conversation the same way.
    await page.keyboard.press("Control+n");
    await expect(
      page.getByRole("button", { name: "Share folder" }),
    ).toBeVisible();
    expect(host.sent("desk_revoke_grant")).toEqual([]);

    const settings = await openSettings(page);
    const entries = settings
      .getByRole("region", { name: "Shared folders" })
      .getByRole("listitem");
    await expect(entries).toHaveCount(2);
    await expect(entries.nth(0)).toContainText(root);
    await expect(entries.nth(1)).toContainText("/Users/test/Taxes");

    await settings.getByRole("button", { name: "Stop sharing Garden" }).click();
    await expect(entries).toHaveCount(1);
    await expect(entries).toContainText("Taxes");
    await settings.getByRole("button", { name: "Stop sharing Taxes" }).click();
    await expect(settings.getByText("No folders are shared.")).toBeVisible();
    expect(host.sent("desk_revoke_grant")).toEqual([
      { grantId: "grant-1" },
      { grantId: "grant-2" },
    ]);
  });

  test("keeps the folder listed, with the reason, when stopping fails", async ({
    page,
  }) => {
    host.failing.desk_revoke_grant = "Task storage is full.";
    await host.attach(page);
    await shareFolder(page);
    const settings = await openSettings(page);
    const entry = settings.getByRole("listitem").filter({ hasText: root });
    await entry.getByRole("button", { name: "Stop sharing Garden" }).click();
    await expect(entry.getByRole("alert")).toHaveText("Task storage is full.");
    host.failing = {};
    await entry.getByRole("button", { name: "Stop sharing Garden" }).click();
    await expect(settings.getByText("No folders are shared.")).toBeVisible();
  });

  test("is absent in the browser preview", async ({ page }) => {
    await page.route("http://127.0.0.1:8080/v1/models", (route) =>
      route.fulfill({ json: { data: [{ id: "flare-local" }] } }),
    );
    await page.goto("/");
    const settings = await openSettings(page);
    await expect(settings.getByText("Appearance")).toBeVisible();
    await expect(settings.getByText("Shared folders")).toHaveCount(0);
  });

  test.describe("on an iPhone", () => {
    test.use({
      userAgent: "Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X)",
    });
    test("is absent, because folder tools don't exist there", async ({
      page,
    }) => {
      await host.attach(page);
      const settings = await openSettings(page);
      await expect(settings.getByText("Appearance")).toBeVisible();
      await expect(settings.getByText("Shared folders")).toHaveCount(0);
    });
  });
});

test.describe("saving an answer as a note", () => {
  const noteDialog = (page: Page) =>
    page.getByRole("dialog", { name: "Save as note" });
  async function answered(page: Page) {
    await host.attach(page);
    await shareFolder(page);
    host.answersPlainly = true;
    await ask(page, "Summarize the plan");
    await expect(page.getByText(answer)).toBeVisible();
  }

  test("the host drafts the note from the answer and its real sources; the user names and edits it, then approves the write", async ({
    page,
  }) => {
    await answered(page);
    await page.getByRole("button", { name: "Save as note" }).click();
    const dialog = noteDialog(page);
    await expect(dialog.getByLabel("File name")).toHaveValue(
      "summarize-the-plan.md",
    );
    await expect(dialog.getByLabel("Note")).toHaveValue(
      `${answer}\n\nSources:\n- plan.md\n`,
    );
    await expect(dialog).toContainText("A file in Garden");
    await expect(dialog).toContainText("Read for this answer: plan.md");
    await expect(dialog).not.toContainText("replaces it");
    expect(host.sent("desk_note_draft")).toEqual([
      {
        conversationId: expect.any(String),
        messageId: "answer-1",
        grantId: "grant-1",
      },
    ]);
    await dialog.getByLabel("File name").fill("opening.md");
    await dialog
      .getByLabel("Note")
      .fill(`${answer}\n\nSources:\n- plan.md\nChecked.`);
    await dialog.getByRole("button", { name: "Review and save" }).click();
    await expect(dialog).toHaveCount(0);
    // The usual card, for the note as the user left it; nothing is written yet.
    await expect(card(page)).toContainText("Create opening.md");
    expect(await card(page).locator("pre").textContent()).toBe(
      `${answer}\n\nSources:\n- plan.md\nChecked.`,
    );
    await expect(page.getByLabel("Note from Flare Desk")).toContainText(
      "Save this answer as a note: opening.md",
    );
    await expect(composer(page)).toBeDisabled();
    const [saved] = host.sent("desk_save_note");
    expect(saved.input).toMatchObject({
      messageId: "answer-1",
      grantId: "grant-1",
      path: "opening.md",
    });
    await card(page).getByRole("button", { name: "Approve and write" }).click();
    await expect(card(page)).toHaveCount(0);
    await expect(page.getByLabel("write_note result")).toContainText(
      "Wrote opening.md",
    );
    await expect(page.getByLabel("Task progress")).toContainText("completed");
    await expect(composer(page)).toBeEnabled();
    await expect(page.getByRole("button", { name: "Retry" })).toHaveCount(0);
  });

  test("a note from a cut-off answer says it may be incomplete, before and on the card", async ({
    page,
  }) => {
    const warning = "so the note may be incomplete";
    host.cutOff = true;
    await answered(page);
    await page.getByRole("button", { name: "Save as note" }).click();
    const dialog = noteDialog(page);
    await expect(dialog.getByRole("note")).toContainText(warning);
    await expect(dialog.getByLabel("Note")).toHaveValue(
      `${answer}\n\nSources:\n- plan.md\n`,
    );
    await dialog.getByRole("button", { name: "Review and save" }).click();
    await expect(card(page)).toContainText(warning);
    await expect(card(page).locator("pre")).not.toContainText(warning);
    await card(page).getByRole("button", { name: "Deny" }).click();

    // A finished answer has no such line in either place.
    host.cutOff = false;
    await page.getByRole("button", { name: "Save as note" }).click();
    await expect(dialog).toBeVisible();
    await expect(dialog).not.toContainText(warning);
    await dialog.getByRole("button", { name: "Review and save" }).click();
    await expect(card(page)).toBeVisible();
    await expect(card(page)).not.toContainText(warning);
  });

  for (const { height, colorScheme } of windows) {
    test(`the dialog and the card keep their titles left at 1200x${height} (${colorScheme})`, async ({
      page,
    }) => {
      await page.setViewportSize({ width: 1200, height });
      await page.emulateMedia({ colorScheme });
      await answered(page);
      await page.getByRole("button", { name: "Save as note" }).click();
      const dialog = noteDialog(page);
      const title = dialog.getByRole("heading", { name: "Save as note" });
      expect(await titleOffset(dialog, title)).toBeLessThan(80);
      // Cancel is a real button, right beside the one that saves.
      const cancel = dialog.getByRole("button", { name: "Cancel" });
      const save = dialog.getByRole("button", { name: "Review and save" });
      await save.scrollIntoViewIfNeeded();
      await expect(save).toBeInViewport({ ratio: 1 });
      await expect(cancel).toBeInViewport({ ratio: 1 });
      await expect(cancel).toHaveCSS("border-top-style", "solid");
      await expect(cancel).toHaveCSS("border-radius", "6px");
      const [left, right] = [
        (await cancel.boundingBox())!,
        (await save.boundingBox())!,
      ];
      expect(right.x - (left.x + left.width)).toBeLessThan(16);
      expect(Math.abs(right.height - left.height)).toBeLessThan(4);

      await save.click();
      const heading = card(page).locator("header");
      expect(
        await titleOffset(card(page), heading.locator("strong")),
      ).toBeLessThan(60);
      // No empty space between the title and the note's text.
      const text = (await heading.locator("small").boundingBox())!;
      const pre = (await card(page).locator("pre").boundingBox())!;
      expect(pre.y - (text.y + text.height)).toBeLessThan(20);
    });
  }

  test("a refused save is explained inside the dialog and keeps the edits", async ({
    page,
  }) => {
    await answered(page);
    host.rejectSave = "Notes must be a file path ending in .md or .txt.";
    await page.getByRole("button", { name: "Save as note" }).click();
    const dialog = noteDialog(page);
    await dialog.getByLabel("File name").fill("opening.txt.bak");
    await dialog.getByLabel("Note").fill("Edited before the refusal.");
    await dialog.getByRole("button", { name: "Review and save" }).click();
    await expect(dialog.getByRole("alert")).toHaveText(
      "Notes must be a file path ending in .md or .txt.",
    );
    await expect(dialog.getByLabel("File name")).toHaveValue("opening.txt.bak");
    await expect(dialog.getByLabel("Note")).toHaveValue(
      "Edited before the refusal.",
    );
    await expect(card(page)).toHaveCount(0);
    host.rejectSave = null;
    await dialog.getByLabel("File name").fill("opening.txt");
    await dialog.getByRole("button", { name: "Review and save" }).click();
    await expect(dialog).toHaveCount(0);
    await expect(card(page)).toContainText("Create opening.txt");
    expect(host.sent("desk_save_note").at(-1).input).toMatchObject({
      grantId: "grant-1",
      path: "opening.txt",
      content: "Edited before the refusal.",
    });
  });

  test("says when the note would replace an existing file", async ({
    page,
  }) => {
    await answered(page);
    host.existing = "old";
    await page.getByRole("button", { name: "Save as note" }).click();
    await expect(noteDialog(page)).toContainText(
      "A file with this name exists; saving replaces it.",
    );
    await noteDialog(page)
      .getByRole("button", { name: "Review and save" })
      .click();
    await expect(card(page)).toContainText("Replace summarize-the-plan.md");
    await expect(card(page)).toContainText("replaces the current file");
    await card(page).getByRole("button", { name: "Deny" }).click();
    await expect(page.getByLabel("Task progress")).toContainText("cancelled");
  });

  test("is offered only with a shared folder, and not while a task runs", async ({
    page,
  }) => {
    await host.attach(page);
    await ask(page, "Hello");
    await expect(page.getByText("Answered without the folder.")).toBeVisible();
    await expect(
      page.getByRole("button", { name: "Save as note" }),
    ).toHaveCount(0);
    await shareFolder(page);
    await expect(
      page.getByRole("button", { name: "Save as note" }),
    ).toBeVisible();
    // A pending approval blocks it like it blocks the composer.
    await ask(page, "Summarize the plan");
    await expect(card(page)).toBeVisible();
    await expect(
      page.getByRole("button", { name: "Save as note" }),
    ).toHaveCount(0);
  });
});

test.describe("reviewing a proposed note", () => {
  test("shows the exact note, waits through a reload, and applies it once", async ({
    page,
  }) => {
    await host.attach(page);
    await shareFolder(page);
    await ask(page, "Summarize the plan");

    await expect(card(page)).toContainText("Create summary.md");
    await expect(card(page)).toContainText(
      `in Garden · ${Buffer.byteLength(note)} bytes`,
    );
    // Shown as written, never rendered as Markdown or HTML.
    expect(await card(page).locator("pre").textContent()).toBe(note);
    await expect(page.getByLabel("Tool calls").first()).toHaveText(
      "Read plan.md",
    );
    await expect(page.getByLabel("Task progress")).toContainText(
      "Waiting for your decision",
    );
    await expect(composer(page)).toBeDisabled();
    await expect(
      page.getByRole("button", { name: "Stop sharing Garden" }),
    ).toBeDisabled();

    await page.reload();
    await page
      .getByRole("button", { name: "Summarize the plan", exact: true })
      .click();
    await expect(card(page)).toBeVisible();
    expect(host.sent("desk_approve")).toEqual([]);

    await card(page).getByRole("button", { name: "Approve and write" }).click();
    await expect(page.getByText("Saved summary.md.")).toBeVisible();
    await expect(page.getByText(noWrite)).toHaveCount(0);
    await expect(card(page)).toHaveCount(0);
    await expect(page.getByLabel("Task progress")).toContainText("completed");
    await expect(composer(page)).toBeEnabled();
    expect(host.sent("desk_approve")).toEqual([{ approvalId: "approval-1" }]);
    expect(host.sent("desk_deny")).toEqual([]);
  });

  test("a note proposed without reading any file is marked, and still decided by the user", async ({
    page,
  }) => {
    await host.attach(page);
    await shareFolder(page);
    host.withoutReading = true;
    await ask(page, "Save a note saying buy milk");
    await expect(card(page)).toContainText("Create summary.md");
    await expect(card(page)).toContainText(
      "Written without reading any file in the folder",
    );
    await card(page).getByRole("button", { name: "Approve and write" }).click();
    await expect(page.getByText("Saved summary.md.")).toBeVisible();
    expect(host.sent("desk_approve")).toEqual([{ approvalId: "approval-1" }]);
  });

  test("an answer that read nothing says so when the user named a file", async ({
    page,
  }) => {
    const unread = "No file was read for this answer, not even plan.md.";
    await host.attach(page);
    await shareFolder(page);
    host.unreadFile = "plan.md";
    await ask(page, "What does plan.md say?");
    await expect(page.getByText("Probably about opening day.")).toBeVisible();
    await expect(page.getByText(unread)).toBeVisible();
    await expect(page.getByText(noWrite)).toHaveCount(0);
  });

  test("a file the app opened is shown as the app's doing, not the model's", async ({
    page,
  }) => {
    await host.attach(page);
    await shareFolder(page);
    host.openedFile = "plan.md";
    await ask(page, "What does plan.md say?");
    await expect(page.getByLabel("Note from Flare Desk")).toHaveText(
      "Flare Desk read plan.md, because your message names it. For this answer the model can't open or write any file.",
    );
    await expect(page.getByLabel("read_file result")).toBeVisible();
    // Only calls the model made are listed as such.
    await expect(page.getByLabel("Tool calls")).toHaveCount(0);
    await expect(page.locator("article.message.assistant")).toHaveCount(1);
    await expect(
      page.getByText(
        "Only the first part of plan.md was read for this answer.",
      ),
    ).toBeVisible();

    // The next question still has the file's text, and still no tools.
    host.openedFile = undefined;
    host.keptFile = "plan.md";
    await ask(page, "And where is that?");
    const line = page.getByLabel("Note from Flare Desk").last();
    await expect(line).toHaveText(
      "The model still has the text of plan.md from your last question. For this answer it can't open or write any file.",
    );
    await expect(line).toBeVisible();
    await expect(page.locator("article.message.assistant")).toHaveCount(2);
  });

  test("a note nobody asked for says so, names the files read, and is not approved by a stray key", async ({
    page,
  }) => {
    await host.attach(page);
    await shareFolder(page);
    host.readFiles = ["inbox.md"];
    host.unrequested = true;
    await composer(page).fill("What does inbox.md ask me to do?");
    await composer(page).press("Enter");
    await expect(card(page)).toContainText(
      "Your last message doesn't clearly ask for a note.",
    );
    await expect(card(page)).toContainText("Written after reading inbox.md.");
    const approve = card(page).getByRole("button", {
      name: "Approve and write",
    });
    await expect(approve).toBeEnabled();
    await expect(approve).not.toBeFocused();
    await page.keyboard.press("Enter");
    await page.keyboard.press("Space");
    await expect(card(page)).toBeVisible();
    expect(host.sent("desk_approve")).toEqual([]);
  });

  test("a note the user asked for names many files briefly and has no warning", async ({
    page,
  }) => {
    await host.attach(page);
    await shareFolder(page);
    host.readFiles = ["a.md", "b.md", "c.md", "d.md", "e.md"];
    await ask(page, "Write a note about the plan");
    await expect(card(page)).toContainText(
      "Written after reading a.md, b.md, c.md and 2 more files.",
    );
    await expect(card(page)).not.toContainText(
      "Your last message doesn't clearly ask for a note",
    );
  });

  test("denying writes nothing and says so", async ({ page }) => {
    await host.attach(page);
    await shareFolder(page);
    await ask(page, "Summarize the plan");
    await card(page).getByRole("button", { name: "Deny" }).click();
    await expect(card(page)).toHaveCount(0);
    await expect(page.getByLabel("write_note result")).toContainText(denied);
    await expect(page.getByText(noWrite)).toBeVisible();
    await expect(page.getByLabel("Task progress")).toContainText("cancelled");
    await expect(composer(page)).toBeEnabled();
    expect(host.sent("desk_deny")).toEqual([{ approvalId: "approval-1" }]);
    expect(host.sent("desk_approve")).toEqual([]);
  });

  test("a file changed after the proposal is reported, not overwritten", async ({
    page,
  }) => {
    host.existing = "a".repeat(64);
    host.changesAfterApproval = true;
    await host.attach(page);
    await shareFolder(page);
    await ask(page, "Summarize the plan");
    await expect(card(page)).toContainText("Replace summary.md");
    await expect(card(page)).toContainText(
      "replaces the current file; it fails if the file changes first",
    );
    await card(page).getByRole("button", { name: "Approve and write" }).click();
    await expect(page.getByLabel("write_note result")).toContainText(changed);
    await expect(page.getByText(noWrite)).toBeVisible();
    await expect(page.getByText("The note was not saved.")).toBeVisible();
    await expect(card(page)).toHaveCount(0);
  });

  for (const action of ["approve", "deny"] as const)
    test(`a failed ${action} keeps the decision open and never offers Retry`, async ({
      page,
    }) => {
      await host.attach(page);
      await shareFolder(page);
      await ask(page, "Summarize the plan");
      host.failing[`desk_${action}`] = "Task storage is full.";
      const name = action === "approve" ? "Approve and write" : "Deny";
      await card(page).getByRole("button", { name }).click();
      await expect(page.getByRole("alert")).toContainText("storage is full");
      await expect(page.getByRole("button", { name: "Retry" })).toHaveCount(0);
      await expect(card(page).getByRole("button", { name })).toBeEnabled();
      // Sent once: a decision is never repeated without another click.
      expect(host.sent(`desk_${action}`)).toHaveLength(1);
      expect(host.sent("desk_submit")).toHaveLength(1);
    });
});

test.describe("a write whose result was never recorded", () => {
  const review = (page: Page) =>
    page.getByRole("region", { name: "Was this note saved?" });
  const progress = (page: Page) => page.getByLabel("Task progress");

  /** The host's state after it was killed during the approved write. */
  async function reopenAfterCrash(page: Page) {
    await host.attach(page);
    await shareFolder(page);
    await ask(page, "Summarize the plan");
    await expect(card(page)).toBeVisible();
    Object.assign(host.snapshot.approvals[0], {
      state: "approved",
      decidedAt: Date.UTC(2026, 11, 24, 12),
    });
    Object.assign(host.task, {
      needsReview: true,
      error: "External action outcome is unknown. Review is required.",
    });
    await page.reload();
    // The list says which conversation needs the user.
    await page
      .getByRole("button", { name: /^Needs your review: Summarize the plan/ })
      .click();
    await expect(review(page)).toBeVisible();
  }

  test("shows what was tried and what is in the folder, and decides nothing", async ({
    page,
  }) => {
    await reopenAfterCrash(page);
    await expect(review(page)).toContainText(
      /You approved: create summary\.md in Garden, .*2026/,
    );
    host.snapshot.phones = { "phone-1": "Alex's iPhone" };
    host.snapshot.approvals[0].decidedBy = {
      device: "phone-1",
      operation: "o",
    };
    await expect(review(page)).toContainText(
      "Approved on Alex's iPhone: create summary.md in Garden",
    );
    await expect(review(page).getByRole("status")).toHaveText(
      host.check.message,
    );
    await review(page).getByText("Show the text you approved").click();
    await expect(review(page).locator("pre")).toHaveText(note);
    await expect(progress(page)).toContainText(
      "Action outcome unknown; review required.",
    );
    // Neither the approval nor a retry is on offer, and the chat waits.
    await expect(card(page)).toHaveCount(0);
    await expect(page.getByRole("alert")).toHaveCount(0);
    await expect(page.getByRole("button", { name: "Retry" })).toHaveCount(0);
    await expect(composer(page)).toBeDisabled();
    host.check = {
      status: "missing",
      message: "There is no file named summary.md in Garden.",
    };
    await review(page).getByRole("button", { name: "Check again" }).click();
    await expect(review(page).getByRole("status")).toHaveText(
      host.check.message,
    );
    expect(host.sent("desk_settle_action")).toEqual([]);
  });

  for (const { height, colorScheme } of windows) {
    test(`keeps its title left and its choices reachable at 1200x${height} (${colorScheme})`, async ({
      page,
    }) => {
      await page.setViewportSize({ width: 1200, height });
      await page.emulateMedia({ colorScheme });
      await reopenAfterCrash(page);
      expect(
        await titleOffset(
          review(page),
          review(page).getByText("Was this note saved?"),
        ),
      ).toBeLessThan(60);
      for (const name of ["It was saved", "It was not saved", "Decide later"]) {
        const choice = review(page).getByRole("button", { name });
        await choice.scrollIntoViewIfNeeded();
        await expect(choice).toBeInViewport({ ratio: 1 });
      }
    });
  }

  test("a saved note clears the warning, stays in the history and can't be retried", async ({
    page,
  }) => {
    await reopenAfterCrash(page);
    await review(page).getByRole("button", { name: "It was saved" }).click();
    await expect(review(page)).toHaveCount(0);
    expect(host.sent("desk_settle_action")).toEqual([
      { taskId: "task-1", outcome: "saved" },
    ]);
    await expect(progress(page)).not.toContainText("unknown");
    await expect(page.getByLabel("write_note result")).toContainText(
      "The user says summary.md was saved.",
    );
    await expect(progress(page)).toContainText("You said the note was saved.");
    await expect(page.getByRole("button", { name: "Retry" })).toHaveCount(0);
    await expect(composer(page)).toBeEnabled();
    await page.reload();
    await page
      .getByRole("button", { name: "Summarize the plan", exact: true })
      .click();
    await expect(progress(page)).toContainText("You said the note was saved.");
    // Nothing was approved or sent again along the way.
    expect(host.sent("desk_approve")).toEqual([]);
    expect(host.sent("desk_submit")).toHaveLength(1);
  });

  test("a note that was not saved can be tried again, with a new approval", async ({
    page,
  }) => {
    await reopenAfterCrash(page);
    await review(page)
      .getByRole("button", { name: "It was not saved" })
      .click();
    await expect(progress(page)).toContainText(
      "You said the note was not saved.",
    );
    expect(host.sent("desk_submit")).toHaveLength(1);
    await page.getByRole("button", { name: "Retry" }).click();
    await expect(card(page)).toBeVisible();
    expect(host.sent("desk_submit")[1].input.retryOf).toBe("task-1");
    expect(host.sent("desk_approve")).toEqual([]);
  });

  test("the user's own note is saved again from its answer, not by asking again", async ({
    page,
  }) => {
    await reopenAfterCrash(page);
    host.task.direct = true;
    await review(page)
      .getByRole("button", { name: "It was not saved" })
      .click();
    await expect(progress(page)).toContainText("not saved");
    await expect(page.getByRole("button", { name: "Retry" })).toHaveCount(0);
  });

  test("the conversation can be deleted without an answer", async ({
    page,
  }) => {
    await reopenAfterCrash(page);
    await page
      .getByRole("button", { name: "Delete Summarize the plan" })
      .click();
    await expect(review(page)).toHaveCount(0);
    await expect(
      page.getByRole("button", { name: /Summarize the plan/ }),
    ).toHaveCount(0);
    expect(host.sent("desk_settle_action")).toEqual([]);
  });

  test("it can be left for later", async ({ page }) => {
    await reopenAfterCrash(page);
    await review(page).getByRole("button", { name: "Decide later" }).click();
    await expect(review(page)).toHaveCount(0);
    await expect(progress(page)).toContainText("review required");
    await expect(composer(page)).toBeDisabled();
    expect(host.sent("desk_settle_action")).toEqual([]);
    await progress(page).getByRole("button", { name: "Review" }).click();
    await expect(review(page)).toBeVisible();
  });

  test("a choice that could not be stored leaves the question open", async ({
    page,
  }) => {
    await reopenAfterCrash(page);
    host.failing.desk_settle_action = "Task storage is full.";
    await review(page).getByRole("button", { name: "It was saved" }).click();
    await expect(page.getByRole("alert")).toContainText("storage is full");
    await expect(page.getByRole("button", { name: "Retry" })).toHaveCount(0);
    await expect(
      review(page).getByRole("button", { name: "It was saved" }),
    ).toBeEnabled();
  });
});
