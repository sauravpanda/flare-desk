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
  /** The user chose a file, rather than cancelling. */
  chosen = true;
  conversations: any[] = [];
  tasks: any[] = [];
  grants: any[] = [];
  status = {
    client: false,
    builtIn: false,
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
      case "gmail_choose_client":
      case "gmail_drop_client":
        if (this.chosen) this.status.client = true;
        return this.chosen;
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
        transformCallback: (fn: unknown) => {
          (window as any).callbacks ??= [];
          return (window as any).callbacks.push(fn) - 1;
        },
        invoke: async (command: string, args: any) => {
          if (command === "plugin:event|listen") {
            (window as any).listeners ??= {};
            (window as any).listeners[args.event] = args.handler;
            return 1;
          }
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
/** What Tauri tells the page while a file is dragged. */
const drag = (page: Page, what: "enter" | "leave" | "drop") =>
  page.evaluate((event) => {
    const { listeners, callbacks } = window as any;
    callbacks[listeners[event]]({ event, id: 1, payload: {} });
  }, `tauri://drag-${what}`);
const section = (page: Page) => page.getByRole("region", { name: /^Gmail/ });

test("connects with Google's file and disconnects", async ({ page }) => {
  const host = new Host(page);
  await host.open();
  const gmail = section(page);
  await gmail.getByRole("button", { name: "Open Google’s setup page" }).click();
  // The host knows the address.
  await expect.poll(() => host.count("gmail_open_setup")).toBe(1);
  const opened = host.calls.find((c) => c.command === "gmail_open_setup")!;
  expect(opened.args).toEqual({});
  await expect(gmail).toContainText("Desktop app");
  await expect(gmail).toContainText("Use this client for an AI-powered agent");
  // Before the sign-in, which follows at once.
  await expect(gmail).toContainText("can’t send, change or delete mail");
  await expect(gmail).toContainText("what a stranger writes can mislead");
  const choose = gmail.getByRole("button", { name: "Choose file…" });

  // Nothing happens if the user chooses none.
  host.chosen = false;
  await choose.click();
  await expect(choose).toBeEnabled();
  expect(host.count("gmail_choose_client")).toBe(1);
  expect(host.count("gmail_sign_in")).toBe(0);
  await expect(gmail).not.toContainText("still holds your client’s secret");

  // A wrong file is explained, and another one can be chosen.
  host.refuse.gmail_choose_client = "This client is for a website.";
  await choose.click();
  await expect(gmail.getByRole("alert")).toContainText("for a website");
  expect(host.count("gmail_sign_in")).toBe(0);
  delete host.refuse.gmail_choose_client;

  host.chosen = true;
  await choose.click();
  await expect(gmail.getByRole("status")).toContainText("in your browser");
  await expect(gmail.getByRole("alert")).toHaveCount(0);
  expect(host.count("gmail_sign_in")).toBe(1);
  await expect(gmail).toContainText(
    "The file still holds your client’s secret",
  );
  await expect(choose).toHaveCount(0);
  Object.assign(host.status, { signingIn: false, account: "alex@example.com" });
  await expect(gmail.getByText("alex@example.com")).toBeVisible();

  await gmail.getByRole("button", { name: "Disconnect…" }).click();
  await expect(gmail.getByRole("button", { name: "Keep it" })).toBeFocused();
  expect(host.count("gmail_disconnect")).toBe(0);
  await gmail.getByRole("button", { name: "Disconnect", exact: true }).click();
  await expect(gmail.getByRole("status")).toHaveText(
    "Gmail is disconnected. Google ended the access.",
  );
  await expect(
    gmail.getByRole("button", { name: "Connect Gmail" }),
  ).toBeVisible();
  await expect(gmail).toContainText("what a stranger writes can mislead");
});

test("needs no setup in a build with a client", async ({ page }) => {
  const host = new Host(page);
  host.status.builtIn = true;
  await host.open();
  const gmail = section(page);
  const connect = gmail.getByRole("button", { name: "Connect Gmail" });
  await expect(connect).toBeVisible();
  await expect(gmail.getByRole("button")).toHaveCount(1);
  await expect(gmail.locator(".gmail-steps")).toHaveCount(0);
  await expect(gmail).toContainText("what a stranger writes can mislead");
  await connect.click();
  await expect(gmail.getByRole("status")).toContainText("in your browser");
  await gmail.getByRole("button", { name: "Cancel sign-in" }).click();
  // The user's own is used instead until they remove it.
  host.status.client = true;
  await page.getByRole("button", { name: "Close settings" }).click();
  await page.getByRole("button", { name: "Settings v0.1" }).click();
  await gmail.getByRole("button", { name: "Remove client" }).click();
  await expect(connect).toBeVisible();
  await expect(gmail.getByRole("button")).toHaveCount(1);
});

test("offers the user's own client beside the build's", async ({ page }) => {
  const host = new Host(page);
  host.status.builtIn = true;
  await host.open();
  const gmail = section(page);
  const own = gmail.getByText("Use your own Google client instead");
  const choose = gmail.getByRole("button", { name: "Choose file…" });
  await expect(own).toBeVisible();
  // Folded away, it takes no file. Nor once it is folded again.
  await own.click();
  await expect(choose).toBeVisible();
  await own.click();
  await expect(gmail.locator(".gmail-drop")).toHaveCount(0);
  await drag(page, "drop");
  await page.waitForTimeout(200);
  expect(host.count("gmail_drop_client")).toBe(0);
  await own.click();
  await choose.click();
  await expect(gmail.getByRole("status")).toContainText("in your browser");
  await expect(own).toHaveCount(0);
  expect(host.status.client).toBe(true);
  expect(host.count("gmail_sign_in")).toBe(1);
});

test("says when the client of a connected account is gone", async ({
  page,
}) => {
  const host = new Host(page);
  const problem = "Flare Desk has no Google client any more.";
  Object.assign(host.status, {
    account: "alex@example.com",
    expired: true,
    problem,
  });
  await host.open();
  const gmail = section(page);
  await expect(gmail.getByRole("alert")).toHaveText(problem);
  await expect(gmail).not.toContainText("Connected.");
  await expect(gmail.getByRole("button")).toHaveCount(1);
  await expect(
    gmail.getByRole("button", { name: "Disconnect…" }),
  ).toBeVisible();
  // Another build with a client can sign in again.
  host.status.builtIn = true;
  await page.getByRole("button", { name: "Close settings" }).click();
  await page.getByRole("button", { name: "Settings v0.1" }).click();
  await gmail.getByRole("button", { name: "Sign in again" }).click();
  await expect(gmail.getByRole("status")).toContainText("in your browser");
});

test("takes a dropped file while it asks for one", async ({ page }) => {
  const host = new Host(page);
  await host.open();
  const gmail = section(page);
  const zone = gmail.locator(".gmail-drop");
  await expect(zone).toBeVisible();
  await drag(page, "enter");
  await expect(zone).toHaveClass(/over/);
  await drag(page, "leave");
  await expect(zone).not.toHaveClass(/over/);
  expect(host.count("gmail_drop_client")).toBe(0);
  await drag(page, "drop");
  await expect(gmail.getByRole("status")).toContainText("in your browser");
  // The page passes on no path.
  expect(
    host.calls.find((c) => c.command === "gmail_drop_client")!.args,
  ).toEqual({});
  expect(host.count("gmail_sign_in")).toBe(1);
  // Later ones aren't meant for it.
  await drag(page, "drop");
  expect(host.count("gmail_drop_client")).toBe(1);
});

test("connects with a pasted ID and secret", async ({ page }) => {
  const host = new Host(page);
  await host.open();
  const gmail = section(page);
  const id = gmail.getByLabel("Client ID");
  await expect(id).toBeHidden();
  await gmail.getByText("Paste the ID and secret instead").click();
  const connect = gmail.getByRole("button", { name: "Connect Gmail" });
  await expect(connect).toBeDisabled();
  await id.fill("1.apps.googleusercontent.com");
  const secret = gmail.getByLabel("Client secret");
  await expect(secret).toHaveAttribute("type", "password");
  await secret.fill("made-up");
  // Return connects, and doesn't save the settings around it.
  host.refuse.gmail_sign_in = "Your browser couldn’t be opened.";
  await secret.press("Enter");
  await expect(gmail.getByRole("alert")).toContainText("Your browser");
  expect(host.count("gmail_set_client")).toBe(1);
  expect(host.count("desk_settings")).toBe(0);
  await expect(secret).toHaveCount(0);
  await expect(gmail).not.toContainText("still holds your client’s secret");
  delete host.refuse.gmail_sign_in;
  await connect.click();
  await expect(gmail.getByRole("status")).toContainText("in your browser");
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
