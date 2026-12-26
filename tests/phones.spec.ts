import { test, expect, type Page } from "@playwright/test";

const settings = {
  endpoint: "http://127.0.0.1:8080",
  model: "flare-local",
  systemPrompt: "Helpful",
  runtime: "http",
};
const offCommand = "tailscale serve --https=7443 off";
const address = "https://studio.example.ts.net:7443";
const phone = (id: string, name: string, more = {}) => ({
  id,
  name,
  login: "alex@example.com",
  mayApprove: false,
  requestEnded: false,
  folders: [] as { id: string; label: string; path: string }[],
  pairedAt: 1,
  lastSeen: null,
  revokedAt: null,
  ...more,
});
type Phones = ReturnType<typeof phone>[];
/** Stands in for the Rust host, which owns the rules and asks the user. */
class Laptop {
  calls: { command: string; args: any }[] = [];
  /** Commands that fail, and what they say. */
  refuse: Record<string, string> = {};
  moved = false;
  /** What the user answers in the laptop's own dialog. */
  allows = false;
  /** Commands that answer only once this is resolved. */
  hold: Record<string, Promise<void>> = {};
  /** The status doesn't mention a new code yet. */
  slow = false;
  status: any = {
    enabled: false,
    listening: false,
    problem: null,
    address: null,
    offCommand,
    phones: [] as Phones,
    folders: [] as { id: string; label: string; path: string }[],
    pairing: null,
  };
  private codes = 0;
  constructor(private page: Page) {}
  on(...phones: Phones) {
    Object.assign(this.status, { enabled: true, listening: true, address });
    this.status.phones = phones;
    return this;
  }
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
    if (command === "phones_status") {
      if (this.refuse[command]) throw this.refuse[command];
      return this.status;
    }
    if (!command.startsWith("phones_") && command !== "desk_settings") return;
    this.calls.push({ command, args });
    if (this.refuse[command]) throw this.refuse[command];
    const find = (id: string) =>
      this.status.phones.find((p: any) => p.id === id);
    switch (command) {
      case "phones_setup": {
        const port = this.moved ? 47616 : 47615;
        return {
          port,
          moved: this.moved,
          command: `tailscale serve --bg --https=7443 http://127.0.0.1:${port}`,
        };
      }
      case "phones_turn_on":
        this.on(...this.status.phones);
        return;
      case "phones_retry":
        Object.assign(this.status, { listening: true, problem: null });
        return;
      case "phones_turn_off":
        Object.assign(this.status, { enabled: false, listening: false });
        return;
      case "phones_rename":
        find(args.id).name = args.name.trim();
        return;
      case "phones_remove":
        find(args.id).revokedAt = 5;
        if (this.status.phones.every((p: any) => p.revokedAt))
          Object.assign(this.status, { enabled: false, listening: false });
        return;
      case "phones_ask_approving":
        // The user answers in the laptop's own dialog.
        Object.assign(find(args.id), {
          mayApprove: this.allows,
          asksToApprove: false,
        });
        return;
      case "phones_stop_approving":
        find(args.id).mayApprove = false;
        return;
      case "phones_dismiss_request":
        find(args.id).requestEnded = false;
        return;
      case "phones_ask_folder":
        if (this.allows)
          find(args.id).folders.push(
            this.status.folders.find((f: any) => f.id === args.grantId),
          );
        return;
      case "phones_stop_folder":
        find(args.id).folders = find(args.id).folders.filter(
          (f: any) => f.id !== args.grantId,
        );
        return;
      case "phones_reset":
        for (const p of this.status.phones) p.revokedAt ??= 5;
        Object.assign(this.status, {
          enabled: false,
          listening: false,
          problem: null,
        });
        return;
      case "phones_pair": {
        const id = `pairing-${++this.codes}`;
        const pairing = {
          id,
          state: "waiting",
          asking: false,
          secondsLeft: 300,
        };
        this.status.pairing = this.slow ? null : pairing;
        return { id, text: `{"id":"${id}"}`, size: 21, path: "M0 0h1v1h-1z" };
      }
      case "phones_end_pairing":
        if (this.status.pairing?.state === "waiting")
          this.status.pairing.state = "refused";
        return;
    }
  }
  async open() {
    await this.page.route("**/v1/models", (route) =>
      route.fulfill({ json: { data: [{ id: "flare-local" }] } }),
    );
    await this.page.exposeFunction(
      "nativeCommand",
      async (command: string, a: any) => {
        const reply = this.reply(command, a);
        await this.hold[command];
        return reply;
      },
    );
    await this.page.addInitScript(() => {
      const copied: string[] = [];
      Object.assign(window, {
        copied,
        isTauri: true,
        __TAURI_INTERNALS__: {
          transformCallback: () => 1,
          invoke: (command: string, args: unknown) =>
            (window as any).nativeCommand(command, args ?? {}),
        },
        __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} },
      });
      Object.defineProperty(navigator, "clipboard", {
        value: { writeText: async (text: string) => void copied.push(text) },
      });
    });
    await this.page.goto("/");
    await this.page.getByRole("button", { name: "Settings v0.1" }).click();
  }
}
const section = (page: Page) =>
  page.getByRole("dialog").getByRole("region", { name: /^Phones/ });
const button = (page: Page, name: string) =>
  section(page).getByRole("button", { name, exact: true });

test("sets up phone access with one command and the address it prints", async ({
  page,
}) => {
  const laptop = new Laptop(page);
  laptop.moved = true;
  await laptop.open();
  await button(page, "Set up phone access").click();
  const command = "tailscale serve --bg --https=7443 http://127.0.0.1:47616";
  await expect(section(page).getByText(command)).toBeVisible();
  await expect(section(page).getByText(/usual port/)).toBeVisible();
  await button(page, "Copy the setup command").click();
  await expect(section(page).getByText("Copied.")).toBeVisible();
  expect(await page.evaluate(() => (window as any).copied)).toEqual([command]);

  await expect(button(page, "Turn on phone access")).toBeDisabled();
  const field = section(page).getByLabel("Paste the address it prints");
  laptop.refuse.phones_turn_on = "That isn't an address from Tailscale.";
  await field.fill("http://studio.example.ts.net");
  // Return turns it on. It doesn't save and close Settings.
  await field.press("Enter");
  await expect(section(page).getByRole("alert")).toHaveText(
    "That isn't an address from Tailscale.",
  );
  await expect(field).toHaveValue("http://studio.example.ts.net");
  laptop.refuse = {};
  await field.fill(address);
  await button(page, "Turn on phone access").click();
  await expect(
    section(page).getByText(`Phones can connect at ${address}.`),
  ).toBeVisible();
  await expect(section(page).getByRole("alert")).toHaveCount(0);
  expect(laptop.calls.at(-1)).toEqual({
    command: "phones_turn_on",
    args: { port: 47616, address },
  });
  expect(laptop.count("desk_settings")).toBe(0);
});

test("pairs a phone, and leaves the decision to the laptop's own dialog", async ({
  page,
}) => {
  const laptop = new Laptop(page).on();
  await laptop.open();
  await button(page, "Pair a phone").click();
  const picture = section(page).getByRole("img", { name: "Pairing code" });
  await expect(picture).toBeVisible();
  await expect(section(page).getByText("Time left: 5:00")).toBeVisible();
  laptop.status.pairing.secondsLeft = 61;
  await expect(section(page).getByText("Time left: 1:01")).toBeVisible();
  await button(page, "Copy the pairing code").click();
  expect(await page.evaluate(() => (window as any).copied)).toEqual([
    '{"id":"pairing-1"}',
  ]);

  // Once a phone used it, the code is gone and this page can't answer.
  laptop.status.pairing.asking = true;
  await expect(section(page).getByText(/Answer the question/)).toBeVisible();
  await expect(picture).toHaveCount(0);
  await expect(
    section(page).getByRole("button", { name: /allow/i }),
  ).toHaveCount(0);
  laptop.status.pairing.state = "allowed";
  laptop.status.phones = [phone("a", "Alex's iPhone", { mayApprove: true })];
  await expect(section(page).getByText("The phone is paired.")).toBeVisible();
  const row = section(page)
    .getByRole("list", { name: "Paired phones" })
    .getByRole("listitem");
  await expect(row).toContainText("alex@example.com");
  await expect(row).toContainText("May approve notes");
  await button(page, "Done").click();
  await expect(button(page, "Pair a phone")).toBeVisible();
});

test("only the laptop's own question lets a phone approve notes", async ({
  page,
}) => {
  const laptop = new Laptop(page).on(phone("a", "Alex's iPhone"));
  await laptop.open();
  const row = section(page).getByRole("listitem");
  const compare = button(page, "Compare the numbers with Alex's iPhone");
  await expect(row).toBeVisible();
  // Nothing to answer until the phone asks.
  await expect(compare).toHaveCount(0);
  const asks = () => (laptop.status.phones[0].asksToApprove = true);
  asks();
  await expect(row).toContainText("Asks to approve notes");
  await expect(row).toContainText("If you didn’t start this on the phone");
  // The user says no there, and nothing here claims otherwise.
  await compare.click();
  await expect.poll(() => laptop.count("phones_ask_approving")).toBe(1);
  await expect(compare).toHaveCount(0);
  await expect(row).not.toContainText("approve notes");

  laptop.allows = true;
  asks();
  await compare.click();
  await expect(row).toContainText("May approve notes");
  await button(page, "Stop Alex's iPhone from approving notes").click();
  await expect(row).not.toContainText("May approve notes");
  expect(laptop.count("phones_ask_approving")).toBe(2);
});

test("a request that has ended can only be dismissed", async ({ page }) => {
  const laptop = new Laptop(page).on(
    phone("a", "Alex's iPhone", { requestEnded: true }),
  );
  await laptop.open();
  const row = section(page).getByRole("listitem");
  await expect(row).toContainText("Its request to approve notes has ended");
  await expect(row).toContainText("If you didn’t start this on the phone");
  await expect(
    button(page, "Compare the numbers with Alex's iPhone"),
  ).toHaveCount(0);
  await button(page, "Dismiss the request from Alex's iPhone").click();
  await expect(row).not.toContainText("has ended");
  expect(laptop.count("phones_dismiss_request")).toBe(1);
  expect(laptop.count("phones_ask_approving")).toBe(0);
});

test("one folder is allowed for one phone, in the laptop's own dialog", async ({
  page,
}) => {
  const laptop = new Laptop(page).on(
    phone("a", "Alex's iPhone"),
    phone("b", "Sam's iPhone"),
  );
  await laptop.open();
  const [row, other] = [0, 1].map((n) =>
    section(page)
      .getByRole("list", { name: "Paired phones" })
      .locator("> li")
      .nth(n),
  );
  await button(page, "Folders for Alex's iPhone").click();
  await expect(row).toContainText("Share a folder in a conversation first");
  laptop.status.folders = [
    { id: "g1", label: "Garden", path: "/Users/alex/Garden" },
    { id: "g2", label: "Kitchen", path: "/Users/alex/Kitchen" },
  ];
  // The user says no, then yes.
  const allow = button(page, "Allow Garden for Alex's iPhone");
  await allow.click();
  await expect(row).not.toContainText("May ask about");
  laptop.allows = true;
  await allow.click();
  await expect(row).toContainText("May ask about: Garden");
  await expect(other).not.toContainText("May ask about");
  const asked = laptop.calls.filter((c) => c.command === "phones_ask_folder");
  expect(asked.map((c) => c.args)).toEqual(
    Array(2).fill({ id: "a", grantId: "g1" }),
  );
  await expect(button(page, "Allow Kitchen for Alex's iPhone")).toBeVisible();
  await button(page, "Stop Alex's iPhone from asking about Garden").click();
  await expect(row).not.toContainText("May ask about");
  await row.getByRole("button", { name: "Done" }).click();
  await expect(button(page, "Rename Alex's iPhone")).toBeVisible();
});

test("an expired code can be replaced, and closing Settings ends a pairing", async ({
  page,
}) => {
  const laptop = new Laptop(page).on();
  await laptop.open();
  await button(page, "Pair a phone").click();
  await expect(section(page).getByText("Time left: 5:00")).toBeVisible();
  laptop.status.pairing.state = "expired";
  await expect(section(page).getByText("The code has expired.")).toBeVisible();
  await expect(section(page).getByRole("img")).toHaveCount(0);
  await button(page, "Make a new code").click();
  await expect(section(page).getByText("Time left: 5:00")).toBeVisible();
  expect(laptop.count("phones_pair")).toBe(2);
  expect(laptop.count("phones_end_pairing")).toBe(0);
  await page.getByRole("button", { name: "Close settings" }).click();
  await expect.poll(() => laptop.count("phones_end_pairing")).toBe(1);
});

test("a new code isn't called over before the host mentions it", async ({
  page,
}) => {
  const laptop = new Laptop(page).on();
  laptop.slow = true;
  await laptop.open();
  await button(page, "Pair a phone").click();
  await expect.poll(() => laptop.count("phones_pair")).toBe(1);
  // Long enough for the page to ask for the status again.
  await page.waitForTimeout(1500);
  await expect(section(page).getByText("The pairing has ended")).toHaveCount(0);
  await expect(button(page, "Make a new code")).toHaveCount(0);
  laptop.status.pairing = {
    id: "pairing-1",
    state: "waiting",
    asking: false,
    secondsLeft: 300,
  };
  await expect(section(page).getByText("Time left: 5:00")).toBeVisible();
  // Once it was mentioned, a code the host forgot is over.
  laptop.status.pairing = null;
  await expect(section(page).getByText("The pairing has ended")).toBeVisible();
});

test("a failed refresh keeps the phones on the screen and tries again", async ({
  page,
}) => {
  const laptop = new Laptop(page).on(phone("a", "Alex's iPhone"));
  await laptop.open();
  const name = section(page).getByText("Alex's iPhone", { exact: true });
  await expect(name).toBeVisible();
  laptop.refuse.phones_status = "The laptop is busy.";
  const notice = section(page).getByText(/couldn’t be refreshed/);
  await expect(notice).toBeVisible();
  await expect(name).toBeVisible();
  delete laptop.refuse.phones_status;
  laptop.status.phones[0].name = "Alex's new iPhone";
  await expect(section(page).getByText("Alex's new iPhone")).toBeVisible();
  await expect(notice).toHaveCount(0);
});

test("a code that arrives after Settings closed is ended", async ({ page }) => {
  const laptop = new Laptop(page).on();
  await laptop.open();
  let arrive = () => {};
  laptop.hold.phones_pair = new Promise((resolve) => (arrive = resolve));
  await button(page, "Pair a phone").click();
  await expect.poll(() => laptop.count("phones_pair")).toBe(1);
  await page.getByRole("button", { name: "Close settings" }).click();
  await expect.poll(() => laptop.count("phones_end_pairing")).toBe(1);
  arrive();
  await expect.poll(() => laptop.count("phones_end_pairing")).toBe(2);
});

test("renames and removes phones, and the last one turns access off", async ({
  page,
}) => {
  const laptop = new Laptop(page).on(
    phone("a", "Alex's iPhone", { lastSeen: 1_700_000_000_000 }),
    phone("b", "Old phone"),
  );
  await laptop.open();
  await expect(section(page).getByText(/Last seen/)).toBeVisible();
  await expect(section(page).getByText(/Not seen since/)).toBeVisible();

  await button(page, "Rename Alex's iPhone").click();
  const field = section(page).getByLabel("New name for Alex's iPhone");
  await field.fill("Alex's new iPhone");
  await field.press("Enter");
  await expect(button(page, "Rename Alex's new iPhone")).toBeVisible();
  expect(laptop.count("desk_settings")).toBe(0);

  await button(page, "Remove Old phone").click();
  await expect(section(page).getByText(/last phone/)).toHaveCount(0);
  await button(page, "Keep it").click();
  expect(laptop.count("phones_remove")).toBe(0);
  await button(page, "Remove Old phone").click();
  laptop.refuse.phones_remove = "The store is busy.";
  await button(page, "Remove phone").click();
  // A failed removal never looks like a success.
  await expect(section(page).getByRole("alert")).toHaveText(
    "The store is busy.",
  );
  laptop.refuse = {};
  await button(page, "Remove phone").click();
  await expect(button(page, "Remove Old phone")).toHaveCount(0);
  await expect(section(page).getByText(offCommand)).toHaveCount(0);

  await button(page, "Remove Alex's new iPhone").click();
  await expect(section(page).getByText(/last phone/)).toBeVisible();
  await button(page, "Remove phone").click();
  await expect(section(page).getByText(offCommand)).toBeVisible();
  await expect(button(page, "Set up phone access")).toBeVisible();
  await section(page).getByText("Removed", { exact: true }).click();
  await expect(
    section(page)
      .getByRole("list", { name: "Removed phones" })
      .getByRole("listitem"),
  ).toHaveCount(2);
});

test("says why phones can't connect, and tries again", async ({ page }) => {
  const laptop = new Laptop(page).on(phone("a", "Alex's iPhone"));
  Object.assign(laptop.status, {
    listening: false,
    problem: "Port 47615 is used by another app. Choose another one.",
  });
  await laptop.open();
  await expect(section(page).getByRole("alert")).toContainText("Port 47615");
  await expect(button(page, "Pair a phone")).toHaveCount(0);
  await button(page, "Try again").click();
  await expect(section(page).getByText(/Phones can connect at/)).toBeVisible();
  await button(page, "Turn off phone access").click();
  await expect(section(page).getByText(offCommand)).toBeVisible();
});

test("a reset asks first, removes every phone and turns access off", async ({
  page,
}) => {
  const laptop = new Laptop(page).on(
    phone("a", "Alex's iPhone"),
    phone("b", "Sam's iPhone"),
  );
  // It is the way out when the key is gone.
  Object.assign(laptop.status, {
    listening: false,
    problem: "This device's key for phone access is missing.",
  });
  await laptop.open();
  await section(page).getByText("Reset phone access").click();
  // Pressing Return twice removes nothing.
  await button(page, "Reset…").press("Enter");
  await expect(button(page, "Keep phones")).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(button(page, "Remove all and reset")).toHaveCount(0);
  const resets = () =>
    laptop.calls.filter((call) => call.command === "phones_reset").length;
  expect(resets()).toBe(0);

  laptop.refuse.phones_reset = "The key couldn't be made.";
  await button(page, "Reset…").click();
  await button(page, "Remove all and reset").click();
  await expect(
    section(page).getByText("The key couldn't be made."),
  ).toBeVisible();
  await expect(section(page).getByLabel("Paired phones")).toBeVisible();

  delete laptop.refuse.phones_reset;
  await button(page, "Remove all and reset").click();
  await expect(section(page).getByLabel("Paired phones")).toHaveCount(0);
  await expect(button(page, "Set up phone access")).toBeVisible();
  await expect(button(page, "Reset…")).toBeVisible();
  expect(resets()).toBe(2);
});

test("an app without phone access shows nothing about it", async ({ page }) => {
  // The switch is off, then a release build, which has no such command.
  for (const refuse of [{}, { phones_status: "Command not found" }]) {
    const laptop = new Laptop(await page.context().newPage());
    laptop.status = null;
    laptop.refuse = refuse as Record<string, string>;
    await laptop.open();
    const other = (laptop as any).page as Page;
    await expect(
      other.getByRole("dialog").getByRole("region", { name: "Your data" }),
    ).toBeVisible();
    await expect(section(other)).toHaveCount(0);
    await expect(other.getByRole("alert")).toHaveCount(0);
  }
  await page.goto("/");
  await page.getByRole("button", { name: "Settings v0.1" }).click();
  await expect(page.getByRole("dialog")).toBeVisible();
  await expect(section(page)).toHaveCount(0);
});
