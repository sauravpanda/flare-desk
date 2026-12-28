import { test, expect, type Page } from "@playwright/test";

const settings = {
  endpoint: "http://127.0.0.1:8080",
  model: "flare-local",
  systemPrompt: "Helpful",
  runtime: "http",
};
const emails = [
  {
    id: "a1",
    thread: "t1",
    name: "Alex Kim",
    address: "alex@example.com",
    subject: "Invoice 88 for the kitchen",
    date: Date.UTC(2026, 2, 3, 12),
    quoted: true,
  },
  {
    id: "a2",
    thread: "t2",
    name: "alex@example.com",
    address: "alex@invoices.example",
    suspicious: true,
    subject: "",
    date: Date.UTC(2026, 2, 2, 12),
    cut: true,
  },
];
/** Stands in for the Rust host, which owns the sign-in and the keys. */
class Host {
  calls: { command: string; args: any }[] = [];
  /** Commands that fail, and what they say. */
  refuse: Record<string, string> = {};
  revoked = true;
  deleted = true;
  cleared = true;
  compacted = true;
  conversations: any[] = [];
  tasks: any[] = [];
  grants: any[] = [];
  status = {
    client: false,
    account: null as string | null,
    expired: false,
    signingIn: false,
    problem: null as string | null,
    leftover: null as { revoked: boolean } | null,
  };
  constructor(private page: Page) {}
  count(command: string) {
    return this.calls.filter((call) => call.command === command).length;
  }
  private reply(command: string, args: any): unknown {
    if (command === "desk_initialize" || command === "desk_snapshot")
      return {
        version: 1,
        deviceId: "desktop",
        conversations: this.conversations,
        tasks: this.tasks,
        grants: this.grants,
        settings,
      };
    if (command === "desk_models") return { models: [], freeBytes: 1 };
    if (command === "desk_capabilities")
      return {
        version: 1,
        provider: "flare-http",
        incremental: true,
        cancellation: "unconfirmed",
        contextTokens: null,
        tools: true,
      };
    if (command === "phones_status") return null;
    this.calls.push({ command, args });
    if (this.refuse[command]) throw this.refuse[command];
    switch (command) {
      case "gmail_status":
        return this.status;
      case "gmail_set_client":
        this.status.client = true;
        return;
      case "gmail_remove_client":
        this.status.client = false;
        return;
      case "gmail_sign_in":
        Object.assign(this.status, { signingIn: true, problem: null });
        return;
      case "gmail_cancel":
        this.status.signingIn = false;
        return;
      case "gmail_disconnect":
        Object.assign(
          this.status,
          this.deleted
            ? { account: null, expired: false, leftover: null }
            : { leftover: { revoked: this.revoked } },
        );
        return {
          revoked: this.revoked,
          deleted: this.deleted,
          cleared: this.cleared,
          compacted: this.compacted,
        };
      case "desk_delete":
        this.conversations = [];
        return this.compacted;
      case "gmail_ask":
      case "desk_submit":
        return this.answer(args.input, command === "gmail_ask");
    }
  }
  /** What the host stores for a question that it has answered. */
  private answer(input: any, mail: boolean) {
    const message = (role: string, content: string, more = {}) => ({
      id: crypto.randomUUID(),
      role,
      content,
      ...more,
    });
    const note = message(
      "assistant",
      "Flare Desk searched Gmail for mail from “Alex” with “invoice” from the last year. The model got 2 emails.",
      { name: "host", mail: emails },
    );
    const answer = message("assistant", "The invoice is 1,240 euros.");
    const { conversation } = input;
    this.conversations = [
      {
        ...conversation,
        messages: [...conversation.messages, ...(mail ? [note] : []), answer],
      },
    ];
    const task = {
      id: crypto.randomUUID(),
      conversationId: conversation.id,
      assistantId: answer.id,
      ownerDevice: "desktop",
      state: "completed",
      grantId: input.grantId,
      settings,
      mail,
    };
    this.tasks.push(task);
    return task;
  }
  async open({ inSettings = true } = {}) {
    await this.page.exposeFunction(
      "gmailTestInvoke",
      (command: string, args: any) => {
        try {
          return { value: this.reply(command, args) };
        } catch (error) {
          return { error };
        }
      },
    );
    await this.page.addInitScript(() => {
      (window as any).isTauri = true;
      (window as any).__TAURI_INTERNALS__ = {
        transformCallback: () => 1,
        invoke: async (command: string, args: any) => {
          const result = await (window as any).gmailTestInvoke(command, args);
          if ("error" in result) throw result.error;
          return result.value ?? null;
        },
      };
    });
    await this.page.route("**/v1/models", (route) =>
      route.fulfill({ json: { data: [{ id: "flare-local" }] } }),
    );
    await this.page.goto("/");
    if (!inSettings) return;
    await this.page.getByRole("button", { name: "Settings v0.1" }).click();
  }
}
const section = (page: Page) => page.getByRole("region", { name: /^Gmail/ });

test("connects with the user's own client and disconnects", async ({
  page,
}) => {
  const host = new Host(page);
  await host.open();
  const gmail = section(page);
  const save = gmail.getByRole("button", { name: "Save client" });
  await expect(save).toBeDisabled();
  await gmail.getByLabel("Client ID").fill("1.apps.googleusercontent.com");
  const secret = gmail.getByLabel("Client secret");
  await expect(secret).toHaveAttribute("type", "password");
  await secret.fill("made-up");
  // Return saves the client, not the settings around it.
  await secret.press("Enter");
  const connect = gmail.getByRole("button", { name: "Connect Gmail" });
  await expect(connect).toBeVisible();
  expect(host.count("desk_settings")).toBe(0);
  await expect(secret).toHaveCount(0);

  await connect.click();
  await expect(gmail.getByRole("status")).toContainText("in your browser");
  await expect(connect).toHaveCount(0);
  Object.assign(host.status, { signingIn: false, account: "alex@example.com" });
  await expect(gmail.getByText("alex@example.com")).toBeVisible();

  await gmail.getByRole("button", { name: "Disconnect…" }).click();
  await expect(gmail.getByRole("button", { name: "Keep it" })).toBeFocused();
  expect(host.count("gmail_disconnect")).toBe(0);
  await gmail.getByRole("button", { name: "Disconnect", exact: true }).click();
  await expect(gmail.getByRole("status")).toHaveText(
    "Gmail is disconnected. Google ended the access.",
  );
  await expect(connect).toBeVisible();
});

test("says when Google didn't confirm the end of the access", async ({
  page,
}) => {
  const host = new Host(page);
  Object.assign(host.status, { client: true, account: "alex@example.com" });
  host.revoked = false;
  await host.open();
  const gmail = section(page);
  await gmail.getByRole("button", { name: "Disconnect…" }).click();
  await gmail.getByRole("button", { name: "Disconnect", exact: true }).click();
  await expect(gmail.getByRole("status")).toContainText(
    "myaccount.google.com/connections",
  );
});

test("an ended sign-in can be renewed, cancelled and fail", async ({
  page,
}) => {
  const host = new Host(page);
  Object.assign(host.status, {
    client: true,
    account: "alex@example.com",
    expired: true,
  });
  await host.open();
  const gmail = section(page);
  await expect(
    gmail.getByText("Your sign-in doesn’t work any more."),
  ).toBeVisible();
  const again = gmail.getByRole("button", { name: "Sign in again" });
  await again.click();
  await gmail.getByRole("button", { name: "Cancel sign-in" }).click();
  await again.click();
  Object.assign(host.status, { signingIn: false, problem: "It didn't work." });
  await expect(gmail.getByRole("alert")).toHaveText("It didn't work.");
  await expect(again).toBeVisible();
});

test("shows a locked Keychain, but nothing in an app without Gmail", async ({
  page,
}) => {
  const host = new Host(page);
  host.refuse.gmail_status = "Command gmail_status not found";
  await host.open();
  await expect(page.getByRole("heading", { name: "Your data" })).toBeVisible();
  await expect.poll(() => host.count("gmail_status")).toBeGreaterThan(0);
  await expect(section(page)).toHaveCount(0);
  await page.getByRole("button", { name: "Close settings" }).click();
  host.refuse.gmail_status = "Flare Desk wasn't allowed to use the Keychain.";
  await page.getByRole("button", { name: "Settings v0.1" }).click();
  await expect(section(page).getByRole("alert")).toContainText("Keychain");
});

test("answers from mail and shows which emails were used", async ({ page }) => {
  const host = new Host(page);
  Object.assign(host.status, { client: true, account: "alex@example.com" });
  host.grants = [
    {
      id: "g",
      device: "desktop",
      root: "/made-up",
      label: "Notes",
      createdAt: 1,
      revokedAt: null,
    },
  ];
  await host.open({ inSettings: false });
  const toggle = page.getByRole("button", { name: "Gmail", exact: true });
  await expect(toggle).toHaveAttribute("aria-pressed", "false");
  await expect(
    page.getByRole("button", { name: "Share folder" }),
  ).toBeVisible();
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-pressed", "true");
  // Never together with a folder.
  await expect(page.getByRole("button", { name: "Share folder" })).toHaveCount(
    0,
  );
  const box = page.getByRole("textbox", { name: "Message Flare" });
  await box.fill("What did Alex say about the invoice?");
  await box.press("Enter");
  const used = page.getByRole("region", { name: "Emails used" });
  await expect(used).toContainText("searched Gmail for mail from “Alex”");
  const [first, second] = [0, 1].map((n) => used.getByRole("listitem").nth(n));
  await expect(used).toContainText("Check the answer before you act on it.");
  await expect(first).toContainText("Invoice 88 for the kitchen");
  await expect(first).toContainText("Alex Kim <alex@example.com>");
  await expect(first).toContainText("2026");
  await expect(first).not.toContainText("Check this sender");
  await expect(first).toContainText("Quoted text was left out.");
  await expect(first).not.toContainText("Only a part");
  await expect(second).toContainText("Check this sender");
  await expect(second).toContainText("alex@invoices.example");
  await expect(second).toContainText("Only a part of it was read.");
  await expect(second).not.toContainText("Quoted text");
  const asked = host.calls.find((call) => call.command === "gmail_ask")!;
  expect(asked.args.input.grantId).toBeNull();
  expect(host.count("desk_submit")).toBe(0);

  // The page names the email, and the host makes the address.
  await first.getByRole("button", { name: /in Gmail$/ }).click();
  const conversationId = asked.args.input.conversation.id;
  expect(host.calls.at(-1)).toEqual({
    command: "gmail_open",
    args: { conversationId, id: "a1" },
  });
  host.refuse.gmail_open = "That email isn't in this conversation.";
  await second.getByRole("button", { name: /in Gmail$/ }).click();
  await expect(used.getByRole("alert")).toContainText("isn't in this");

  // It stays on for this conversation. Off again, it still gets no folder.
  await expect(toggle).toHaveAttribute("aria-pressed", "true");
  await toggle.click();
  await expect(page.getByRole("button", { name: "Share folder" })).toHaveCount(
    0,
  );
  await box.fill("Thanks");
  await box.press("Enter");
  await expect.poll(() => host.count("desk_submit")).toBe(1);
  await page.getByRole("button", { name: /^New conversation/ }).click();
  await expect(toggle).toHaveAttribute("aria-pressed", "false");
  await expect(
    page.getByRole("button", { name: "Share folder" }),
  ).toBeVisible();
});

test("offers no mail before an account is connected", async ({ page }) => {
  const host = new Host(page);
  host.status.client = true;
  await host.open({ inSettings: false });
  const toggle = page.getByRole("button", { name: "Gmail", exact: true });
  await expect.poll(() => host.count("gmail_status")).toBeGreaterThan(0);
  await expect(toggle).toHaveCount(0);
  // It comes with the account.
  await page.getByRole("button", { name: "Settings v0.1" }).click();
  host.status.account = "alex@example.com";
  await page.getByRole("button", { name: "Close settings" }).click();
  await expect(toggle).toBeVisible();
  // And goes with a disconnect, even one that left the key behind.
  await page.getByRole("button", { name: "Settings v0.1" }).click();
  host.status.leftover = { revoked: true };
  await page.getByRole("button", { name: "Close settings" }).click();
  await expect(toggle).toHaveCount(0);
});

test("says what disconnecting removes, and what it couldn't", async ({
  page,
}) => {
  const host = new Host(page);
  Object.assign(host.status, { client: true, account: "alex@example.com" });
  host.cleared = false;
  await host.open();
  const gmail = section(page);
  await gmail.getByRole("button", { name: "Disconnect…" }).click();
  await expect(gmail).toContainText("Every answer that used your mail is");
  await expect(gmail).toContainText("Copies in your backups are not removed");
  await gmail.getByRole("button", { name: "Disconnect", exact: true }).click();
  const said = gmail.getByRole("status");
  await expect(said).toContainText("tries again before your next question");
  // Removed, but maybe not from the file yet.
  Object.assign(host.status, { account: "alex@example.com" });
  Object.assign(host, { cleared: true, compacted: false });
  await page.getByRole("button", { name: "Close settings" }).click();
  await page.getByRole("button", { name: "Settings v0.1" }).click();
  await gmail.getByRole("button", { name: "Disconnect…" }).click();
  await gmail.getByRole("button", { name: "Disconnect", exact: true }).click();
  await expect(said).toContainText("Answers from your mail are removed.");
  await expect(said).toContainText("until Flare Desk opens again");
});

test("says when parts of a deleted conversation may stay", async ({ page }) => {
  const host = new Host(page);
  host.conversations = [
    { id: "c1", title: "Invoice", messages: [], updatedAt: 1 },
  ];
  host.compacted = false;
  await host.open();
  await page.getByRole("button", { name: "Close settings" }).click();
  await page.getByRole("button", { name: "Delete Invoice" }).click();
  await expect(page.getByRole("alert")).toContainText(
    "The conversation is deleted. Parts of the text may stay",
  );
});

test("says when the key is still on the Mac, and tries again", async ({
  page,
}) => {
  const host = new Host(page);
  Object.assign(host.status, { client: true, account: "alex@example.com" });
  Object.assign(host, { deleted: false, revoked: false });
  await host.open();
  const gmail = section(page);
  await gmail.getByRole("button", { name: "Disconnect…" }).click();
  await gmail.getByRole("button", { name: "Disconnect", exact: true }).click();
  await expect(gmail.getByText("Not disconnected completely.")).toBeVisible();
  const alert = gmail.getByRole("alert");
  await expect(alert).toContainText("couldn’t delete the key");
  await expect(alert).toContainText("myaccount.google.com/connections");
  await expect(
    gmail.getByRole("button", { name: /Sign in|Connect/ }),
  ).toHaveCount(0);
  host.revoked = true;
  const again = gmail.getByRole("button", { name: "Delete the key" });
  await again.click();
  await expect(alert).toContainText("Google ended the access");
  host.deleted = true;
  await again.click();
  await expect(gmail.getByRole("status")).toContainText("is disconnected");
  await expect(alert).toHaveCount(0);
});
