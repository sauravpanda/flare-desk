import { test, expect, type Page } from "@playwright/test";

const root = "/Users/test/Garden";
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
  private handle(command: string, args: any) {
    if (command === "desk_initialize" || command === "desk_snapshot")
      return this.snapshot;
    this.calls.push({ command, args });
    if (this.failing[command]) throw this.failing[command];
    switch (command) {
      case "plugin:dialog|open":
        return this.picked;
      case "desk_grant_folder": {
        const grant = {
          id: `grant-${this.snapshot.grants.length + 1}`,
          device: "desktop",
          root: args.path,
          label: args.path.split("/").pop(),
          createdAt: 1,
          revokedAt: null,
        };
        this.snapshot.grants.push(grant);
        return grant;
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
      default:
        throw new Error(`Unexpected command: ${command}`);
    }
  }
  private submit(input: any) {
    const grant = this.snapshot.grants.find((g: any) => g.id === input.grantId);
    if (input.grantId && (!grant || grant.revokedAt))
      throw "The folder grant was revoked.";
    const n = this.snapshot.tasks.length + 1;
    const task = {
      id: `task-${n}`,
      ownerDevice: "desktop",
      conversationId: input.conversation.id,
      state: grant ? "waiting-for-approval" : "completed",
      attempt: 1,
      error: null,
      cancellation: "none",
      needsReview: false,
      grantId: input.grantId,
      budget: { toolCalls: 8 },
      toolCallsUsed: grant ? 2 : 0,
    };
    this.snapshot.tasks.push(task);
    const reply = { id: `reply-${n}`, role: "assistant", content: "" };
    this.snapshot.conversations = [
      {
        ...input.conversation,
        messages: [
          ...input.conversation.messages,
          ...(grant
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
            : [{ ...reply, content: "Answered without the folder." }]),
        ],
      },
    ];
    if (grant)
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
      });
    return task;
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
      content: !approve
        ? denied
        : failed
          ? changed
          : '{"path":"summary.md","written":true}',
    });
    if (approve)
      this.messages.push({
        id: "done",
        role: "assistant",
        content: failed ? "The note was not saved." : "Saved summary.md.",
      });
  }
}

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
    expect(host.sent("plugin:dialog|open")).toEqual([
      { options: expect.objectContaining({ directory: true }) },
    ]);
    expect(host.sent("desk_grant_folder")).toEqual([{ path: root }]);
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

  test("shares nothing when the picker is cancelled", async ({ page }) => {
    host.picked = null;
    await host.attach(page);
    await page.getByRole("button", { name: "Share folder" }).click();
    await expect.poll(() => host.sent("plugin:dialog|open").length).toBe(1);
    await expect(
      page.getByRole("button", { name: "Share folder" }),
    ).toBeEnabled();
    expect(host.sent("desk_grant_folder")).toEqual([]);
    await expect(page.getByRole("alert")).toHaveCount(0);
  });

  test("explains a folder that can't be shared", async ({ page }) => {
    const reason = "Share a specific folder, not the whole disk.";
    host.picked = "/";
    host.failing.desk_grant_folder = reason;
    await host.attach(page);
    await page.getByRole("button", { name: "Share folder" }).click();
    await expect(page.getByRole("alert")).toContainText(reason);
    await expect(
      page.getByRole("button", { name: "Share folder" }),
    ).toBeVisible();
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
    await expect(card(page)).toHaveCount(0);
    await expect(page.getByLabel("Task progress")).toContainText("completed");
    await expect(composer(page)).toBeEnabled();
    expect(host.sent("desk_approve")).toEqual([{ approvalId: "approval-1" }]);
    expect(host.sent("desk_deny")).toEqual([]);
  });

  test("denying writes nothing and says so", async ({ page }) => {
    await host.attach(page);
    await shareFolder(page);
    await ask(page, "Summarize the plan");
    await card(page).getByRole("button", { name: "Deny" }).click();
    await expect(card(page)).toHaveCount(0);
    await expect(page.getByLabel("write_note result")).toContainText(denied);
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
    await expect(page.getByText("The note was not saved.")).toBeVisible();
    await expect(card(page)).toHaveCount(0);
  });

  test("a write with an unknown outcome offers no decision or retry", async ({
    page,
  }) => {
    await host.attach(page);
    await shareFolder(page);
    await ask(page, "Summarize the plan");
    await expect(card(page)).toBeVisible();
    // What restart recovery records after a crash during the write.
    host.snapshot.approvals[0].state = "approved";
    Object.assign(host.task, {
      needsReview: true,
      error: "External action outcome is unknown. Review is required.",
    });
    await expect(page.getByLabel("Task progress")).toContainText(
      "Action outcome unknown; review required.",
    );
    await expect(card(page)).toHaveCount(0);
    await expect(page.getByRole("button", { name: "Retry" })).toHaveCount(0);
  });
});
