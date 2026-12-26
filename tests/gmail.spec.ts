import { test, expect, type Page } from "@playwright/test";

const settings = {
  endpoint: "http://127.0.0.1:8080",
  model: "flare-local",
  systemPrompt: "Helpful",
  runtime: "http",
};
/** Stands in for the Rust host, which owns the sign-in and the keys. */
class Host {
  calls: { command: string; args: any }[] = [];
  /** Commands that fail, and what they say. */
  refuse: Record<string, string> = {};
  revoked = true;
  deleted = true;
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
        conversations: [],
        tasks: [],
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
        return { revoked: this.revoked, deleted: this.deleted };
    }
  }
  async open() {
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
  await expect(gmail.getByText("Your sign-in has ended.")).toBeVisible();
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
