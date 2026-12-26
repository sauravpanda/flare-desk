import { test, expect, type Page } from "@playwright/test";

test.use({
  userAgent:
    "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148",
  viewport: { width: 390, height: 844 },
});
const settings = {
  endpoint: "http://127.0.0.1:8080",
  model: "flare-local",
  systemPrompt: "Helpful",
  runtime: "http",
};
const summary = (id: string, title: string, state: string, more = {}) => ({
  id,
  conversationId: `c-${id}`,
  title,
  state,
  sequence: 1,
  error: null,
  cancellation: "none",
  needsReview: false,
  model: "m",
  folder: null,
  requestedBy: null,
  ...more,
});
const message = (id: string, role: string, text: string, more = {}) => ({
  id,
  role,
  text,
  interrupted: false,
  ...more,
});
const view = (more = {}): any => ({
  laptop: "host-1",
  name: "studio",
  connection: "connected",
  tasks: [
    summary("t1", "Plan the week", "running", { folder: "Notes" }),
    summary("t2", "Sort the photos", "completed", {
      requestedBy: "Alex's iPhone",
    }),
  ],
  more: false,
  busy: true,
  folders: null,
  task: null,
  live: false,
  notShown: null,
  updatedAt: 1_700_000_000_000,
  unanswered: null,
  renewing: false,
  canStop: false,
  canDeny: [],
  approving: null,
  ...more,
});
/** Stands in for the phone's Rust host, which owns the connection. */
class Phone {
  calls: { command: string; args: any }[] = [];
  refuse: Record<string, string> = {};
  answers: Record<string, unknown> = {};
  /** Holds up the answer to a command, which is then as it is by that time. */
  before: Record<string, () => Promise<void> | void> = {};
  status: any = {
    canPair: true,
    softwareKey: false,
    laptop: null,
    pairing: null,
    notice: null,
  };
  /** What the laptop has. */
  conversations: Record<string, any> = {
    t1: {
      messages: [
        message("m1", "user", "Plan my week"),
        message("m2", "tool", "", { tool: "read_file", sources: ["a.md"] }),
        // Marked so until it is finished, as the host does.
        message("m3", "assistant", "Monday: **rest**", { interrupted: true }),
      ],
      approvals: [],
    },
  };
  constructor(readonly page: Page) {}
  commands(command: string) {
    return this.calls.filter((c) => c.command === command);
  }
  /** Changes the state, and tells the page as the host does. */
  async change(change: (status: any) => void) {
    change(this.status);
    await this.page.evaluate(() => (window as any).emitChange());
  }
  private async reply(command: string, args: any): Promise<unknown> {
    if (command === "desk_initialize" || command === "desk_snapshot")
      return {
        version: 1,
        deviceId: "phone",
        conversations: [
          { id: "local", title: "Kept here", updatedAt: 1, messages: [] },
        ],
        tasks: [],
        settings,
      };
    if (command === "desk_models") return { models: [], freeBytes: 1 };
    if (command === "companion_status") {
      if (this.refuse[command]) throw this.refuse[command];
      return this.status;
    }
    if (
      !/^(companion_|lock_test_|approval_key_test|plugin:barcode)/.test(command)
    )
      return;
    this.calls.push({ command, args });
    await this.before[command]?.();
    if (this.refuse[command]) throw this.refuse[command];
    if (command === "companion_watch") {
      const { laptop } = this.status;
      const row = laptop.tasks.find((t: any) => t.id === args.task);
      const conversation = this.conversations[args.task];
      if (conversation) {
        laptop.task = { ...row, ...conversation };
        laptop.live = true;
        laptop.canStop = row.state === "running";
      }
      void this.change(() => {});
    }
    if (command === "companion_unwatch" && this.status.laptop)
      Object.assign(this.status.laptop, {
        task: null,
        live: false,
        canStop: false,
      });
    return this.answers[command];
  }
  async open() {
    await this.page.route("**/v1/models", (route) =>
      route.fulfill({ json: { data: [{ id: "flare-local" }] } }),
    );
    await this.page.exposeFunction("nativeCommand", (command: string, a: any) =>
      this.reply(command, a),
    );
    await this.page.addInitScript(() => {
      const callbacks: ((event: unknown) => void)[] = [];
      let changed = -1;
      Object.assign(window, {
        isTauri: true,
        emitChange: () => callbacks[changed]?.({ payload: null }),
        __TAURI_INTERNALS__: {
          transformCallback: (callback: (event: unknown) => void) =>
            callbacks.push(callback) - 1,
          invoke: (command: string, args: any) => {
            if (command === "plugin:event|listen") {
              if (args.event === "companion-changed") changed = args.handler;
              return Promise.resolve(1);
            }
            return (window as any).nativeCommand(command, args ?? {});
          },
        },
        __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} },
      });
    });
    await this.page.goto("/");
  }
  async openLaptop() {
    await this.open();
    await this.page
      .getByRole("radio", { name: /^On (studio|my laptop)$/ })
      .check();
  }
}
const button = (page: Page, name: string | RegExp) =>
  page.getByRole("button", { name, exact: true });

test("pairs with a pasted code and shows the digits", async ({ page }) => {
  const phone = new Phone(page);
  await phone.openLaptop();
  await expect(button(page, "Pair with this code")).toBeDisabled();
  phone.refuse.companion_pair = "bad-code";
  await page.getByLabel("Or paste the code as text").fill("nonsense");
  await button(page, "Pair with this code").click();
  await expect(page.getByRole("alert")).toContainText("isn’t a pairing code");
  phone.refuse = {};
  await page.getByLabel("Or paste the code as text").fill('{"v":1}');
  await page.getByLabel("This phone’s name on the laptop").fill("Alex's phone");
  await button(page, "Pair with this code").click();
  await expect
    .poll(() => phone.commands("companion_pair").at(-1)?.args)
    .toEqual({ code: '{"v":1}', name: "Alex's phone" });

  await phone.change((s) => (s.pairing = { stage: "connecting" }));
  await expect(
    page.getByRole("heading", { name: "Pairing with your laptop" }),
  ).toBeFocused();
  await phone.change(
    (s) => (s.pairing = { stage: "confirm", digits: "482913" }),
  );
  await expect(page.getByText("482 913")).toBeVisible();
  await expect(page.getByText("Digits: 4 8 2 9 1 3")).toBeAttached();
  await expect(page.getByRole("status")).toContainText(
    "Confirm on your laptop",
  );
  await phone.change(
    (s) => (s.pairing = { stage: "no-answer", digits: "482913" }),
  );
  await button(page, "Try again").click();
  await expect.poll(() => phone.commands("companion_ask_again").length).toBe(1);
  for (const [stage, text] of [
    [{ stage: "refused" }, "Your laptop said no."],
    [{ stage: "expired" }, "The code has expired."],
    [{ stage: "failed", reason: "pairing-used" }, "Another phone used this"],
  ] as const) {
    await phone.change((s) => (s.pairing = stage));
    await expect(page.getByRole("status")).toContainText(text);
  }
  await button(page, "Back").click();
  await expect
    .poll(() => phone.commands("companion_end_pairing").length)
    .toBe(1);
  // Paired: the tasks there, and what is left over from before.
  await phone.change((s) => {
    s.pairing = null;
    s.laptop = view();
    s.notice = { kind: "listed-twice", laptop: "studio" };
  });
  await expect(
    page.getByText(/still list this phone from before/),
  ).toBeVisible();
  await button(page, "OK").click();
  await expect
    .poll(() => phone.commands("companion_dismiss_notice").length)
    .toBe(1);
  await expect(page.getByRole("radio", { name: "On studio" })).toBeChecked();
  await expect(
    page.getByRole("region", { name: "Tasks on studio" }),
  ).toBeVisible();
});

test("scans a code, and the camera can be cancelled", async ({ page }) => {
  const phone = new Phone(page);
  const scan = "plugin:barcode-scanner|scan";
  const ask = "plugin:barcode-scanner|request_permissions";
  phone.answers[ask] = { camera: "denied" };
  await phone.openLaptop();
  await button(page, "Scan the code").click();
  await expect(page.getByRole("alert")).toContainText("may not use the camera");
  expect(phone.commands(scan)).toHaveLength(0);

  phone.answers[ask] = { camera: "granted" };
  let found = (_: unknown) => {};
  let failed = (_: unknown) => {};
  phone.answers[scan] = new Promise((resolve, reject) => {
    found = resolve;
    failed = reject;
  });
  await button(page, "Scan the code").click();
  const camera = page.getByRole("dialog", { name: /Point the camera/ });
  await expect(camera).toBeVisible();
  // The camera's picture is behind the page.
  await expect(page.locator("html")).toHaveClass("scanning");
  await expect(page.locator("#root")).toBeHidden();
  await page.keyboard.press("Escape");
  await expect(camera).toHaveCount(0);
  await expect
    .poll(() => phone.commands("plugin:barcode-scanner|cancel").length)
    .toBe(1);
  failed("cancelled");
  await expect(page.locator("html")).not.toHaveClass("scanning");
  await expect(page.getByRole("alert")).toHaveCount(0);

  phone.answers[scan] = new Promise((resolve) => (found = resolve));
  await button(page, "Scan the code").click();
  await expect(camera).toBeVisible();
  found({ content: "the code" });
  await expect
    .poll(() => phone.commands("companion_pair").at(-1)?.args.code)
    .toBe("the code");
  await expect(camera).toHaveCount(0);

  // The Simulator has no camera, and says where its key is.
  await phone.change((s) => (s.softwareKey = true));
  await expect(button(page, "Scan the code")).toHaveCount(0);
  await expect(page.getByText(/key is in a plain file/)).toBeVisible();
  // A phone with no place for a key can't pair at all.
  await phone.change((s) => (s.canPair = false));
  await expect(page.getByLabel(/code as text/)).toHaveCount(0);
  await expect(page.getByText(/no safe place for its key/)).toBeVisible();
});

test("lists, watches and stops a task with the keyboard", async ({ page }) => {
  const phone = new Phone(page);
  phone.status.laptop = view({ more: true });
  await phone.openLaptop();
  await expect(page.getByText("Connected to studio")).toBeVisible();
  const row = page.getByRole("button", { name: /Plan the week/ });
  await expect(row).toContainText("Running · Folder: Notes");
  await expect(
    page.getByRole("button", { name: /Sort the photos/ }),
  ).toContainText("Done · From Alex's iPhone");
  await button(page, "Show older tasks").click();
  await expect.poll(() => phone.commands("companion_older").length).toBe(1);

  await row.focus();
  await page.keyboard.press("Enter");
  await expect(
    page.getByRole("heading", { name: "Plan the week" }),
  ).toBeFocused();
  await expect(page.getByRole("status")).toHaveText(
    "On studio · Running · Folder: Notes",
  );
  const talk = page.getByRole("region", { name: "Conversation on studio" });
  await expect(talk).toContainText("Monday: rest");
  await expect(talk).toContainText("ON STUDIO");
  await expect(talk).toContainText("Read a.md on studio");
  await phone.change((s) => {
    s.laptop.task.messages.at(-1).text += "\n\nTuesday: work";
  });
  await expect(talk).toContainText("Tuesday: work");

  await button(page, "Stop on studio").focus();
  await page.keyboard.press("Enter");
  await expect
    .poll(() => phone.commands("companion_stop").at(-1)?.args)
    .toEqual({ task: "t1" });
  await phone.change((s) => {
    s.laptop.tasks[0].state = "cancelled";
    s.laptop.task.state = "cancelled";
    s.laptop.canStop = false;
  });
  await expect(page.getByRole("status")).toHaveText(
    "On studio · Stopped · Folder: Notes",
  );
  await expect(talk.getByText("Response interrupted")).toBeVisible();
  const withheld = page.getByText(
    "Earlier files and pages weren’t used for this answer. To use them, ask on studio.",
  );
  await expect(withheld).toHaveCount(0);
  await phone.change((s) => (s.laptop.task.messages.at(-1).withheld = true));
  await expect(withheld).toBeVisible();
  await phone.change((s) => {
    s.laptop.tasks[0].state = "completed";
    s.laptop.task.state = "completed";
    s.laptop.task.messages.at(-1).cutOff = true;
  });
  await expect(page.getByRole("status")).toHaveText(
    "On studio · Stopped at the length limit · Folder: Notes",
  );
  await expect(
    talk.getByText("this reply reached its length limit"),
  ).toBeVisible();
  await expect(button(page, "Stop on studio")).toHaveCount(0);
  await button(page, "Tasks on studio").click();
  // Back where the user was.
  await expect(row).toBeFocused();
  await expect
    .poll(() => phone.commands("companion_unwatch").length)
    .toBeGreaterThan(0);
});

test("a lost connection keeps the text and disables stopping", async ({
  page,
}) => {
  const phone = new Phone(page);
  phone.status.laptop = view();
  await phone.openLaptop();
  await page.getByRole("button", { name: /Plan the week/ }).click();
  await expect(button(page, "Stop on studio")).toBeEnabled();
  await phone.change((s) =>
    Object.assign(s.laptop, {
      connection: "unreachable",
      live: false,
      canStop: false,
    }),
  );
  await expect(
    page.getByText(
      "Connection lost. Losing it doesn’t stop the task on studio.",
    ),
  ).toBeVisible();
  await expect(page.getByText(/Last updated at/)).toBeVisible();
  await expect(page.getByText("Response interrupted")).toHaveCount(0);
  await expect(page.getByText("Monday: rest")).toBeVisible();
  await expect(button(page, "Stop on studio")).toBeDisabled();
  const before = phone.commands("companion_refresh").length;
  await button(page, "Try again").click();
  await expect
    .poll(() => phone.commands("companion_refresh").length)
    .toBeGreaterThan(before);

  // The request to stop it got no answer.
  await phone.change((s) => {
    s.laptop.connection = "connected";
    s.laptop.unanswered = {
      id: "op",
      task: "t1",
      text: null,
      conversation: null,
      delivery: "checking",
    };
  });
  await expect(page.getByText(/Checking whether studio got/)).toBeVisible();
  await expect(button(page, "Send again")).toHaveCount(0);
  await expect(button(page, "Stop on studio")).toHaveCount(0);
  await phone.change((s) => (s.laptop.unanswered.delivery = "not-sent"));
  expect(phone.commands("companion_send_again")).toHaveLength(0);
  await button(page, "Send again").click();
  await expect
    .poll(() => phone.commands("companion_send_again").at(-1)?.args)
    .toEqual({ operation: "op" });
  await button(page, "Don’t send").click();
  await expect
    .poll(() => phone.commands("companion_dismiss").at(-1)?.args)
    .toEqual({ operation: "op" });
});

test("asks the laptop something and replies there", async ({ page }) => {
  const phone = new Phone(page);
  phone.status.laptop = view();
  await phone.openLaptop();
  const box = page.getByRole("textbox", { name: "Ask studio" });
  const send = button(page, "Send to studio");
  await expect(send).toBeDisabled();
  await box.fill("é".repeat(17_000));
  await expect(page.getByRole("alert")).toHaveText("This is too long to send.");
  await expect(send).toBeDisabled();

  // A refused message stays in the box, also after a look elsewhere.
  phone.refuse.companion_send = "busy";
  await box.fill("  Write a plan ");
  await send.click();
  await expect(page.getByRole("alert")).toContainText(
    "studio is working on another task",
  );
  await page.getByRole("button", { name: /Plan the week/ }).click();
  // It runs, so there is nothing to reply to yet.
  await expect(button(page, "Stop on studio")).toBeVisible();
  await expect(page.getByRole("textbox")).toHaveCount(0);
  await button(page, "Tasks on studio").click();
  await expect(box).toHaveValue("  Write a plan ");

  phone.refuse = {};
  phone.answers.companion_send = { task: "t1", changed: false };
  await box.focus();
  await page.keyboard.press("Control+Enter");
  await expect
    .poll(() => phone.commands("companion_send").at(-1)?.args)
    .toEqual({ text: "Write a plan", after: null, folder: null });
  await expect(
    page.getByRole("heading", { name: "Plan the week" }),
  ).toBeFocused();

  // The task is done, and its conversation goes on.
  await phone.change((s) => {
    s.laptop.tasks[0].state = "completed";
    s.laptop.task.state = "completed";
    s.laptop.canStop = false;
  });
  const reply = page.getByRole("textbox", { name: "Reply on studio" });
  await expect(page.getByText(/read earlier stay on studio/)).toBeVisible();
  await reply.fill("And Tuesday?");
  phone.answers.companion_send = { task: "t1", changed: true };
  await send.click();
  await expect
    .poll(() => phone.commands("companion_send").at(-1)?.args)
    .toEqual({
      text: "And Tuesday?",
      after: [phone.status.laptop.task.conversationId, "m3"],
      folder: null,
    });
  await expect(page.getByRole("alert")).toContainText(
    "This conversation has changed on studio",
  );
  await expect(reply).toHaveValue("And Tuesday?");
});

test("a message without an answer is sent again only by the user", async ({
  page,
}) => {
  const phone = new Phone(page);
  phone.status.laptop = view();
  phone.refuse.companion_send = "unanswered";
  await phone.openLaptop();
  const box = page.getByRole("textbox", { name: "Ask studio" });
  await box.fill("Write a plan");
  await button(page, "Send to studio").click();
  // It is kept by the host, which shows it from here on.
  await expect(box).toHaveValue("");
  await expect(page.getByRole("alert")).toHaveCount(0);
  await phone.change((s) => {
    s.laptop.unanswered = {
      id: "op",
      task: null,
      text: "Write a plan",
      conversation: null,
      delivery: "sending",
    };
  });
  await box.fill("Another");
  await expect(button(page, "Send to studio")).toBeDisabled();
  await expect(page.getByText(/Checking whether/)).toHaveCount(0);
  await phone.change((s) => (s.laptop.unanswered.delivery = "checking"));
  await expect(
    page.getByText("Checking whether studio got your message…"),
  ).toBeVisible();
  await expect(page.getByText("Write a plan")).toBeVisible();
  await expect(button(page, "Stop checking")).toBeVisible();
  await expect(page.getByText(/may still get it and answer it/)).toBeVisible();
  await expect(button(page, "Send again")).toHaveCount(0);

  // It arrived, and is gone there: nothing to send again.
  await phone.change((s) => (s.laptop.unanswered.delivery = "deleted"));
  await expect(page.getByText(/was deleted there since/)).toBeVisible();
  await expect(button(page, "Send again")).toHaveCount(0);

  await phone.change((s) => (s.laptop.unanswered.delivery = "not-sent"));
  await expect(page.getByText(/may still get it/)).toHaveCount(0);
  expect(phone.commands("companion_send_again")).toHaveLength(0);
  // Not sending it puts it back, but never over something newer.
  await button(page, "Don’t send").click();
  await expect.poll(() => phone.commands("companion_dismiss").length).toBe(1);
  await expect(box).toHaveValue("Another");
  await box.fill("");
  await button(page, "Don’t send").click();
  await expect(box).toHaveValue("Write a plan");
  phone.answers.companion_send_again = { task: "t1", changed: false };
  await button(page, "Send again").click();
  await expect(
    page.getByRole("heading", { name: "Plan the week" }),
  ).toBeFocused();
  expect(phone.commands("companion_send")).toHaveLength(1);
});

test("asks about one folder, for one message", async ({ page }) => {
  const phone = new Phone(page);
  phone.status.laptop = view();
  await phone.openLaptop();
  const box = page.getByRole("textbox", { name: "Ask studio" });
  const send = button(page, "Send to studio");
  const choice = page.getByRole("combobox", { name: "Folder" });
  const none = page.getByText(/may not ask about any folder on studio yet/);
  // The laptop hasn't said, as an older one never does.
  await expect.poll(() => phone.commands("companion_folders").length).toBe(1);
  await expect(box).toBeVisible();
  await expect(choice).toHaveCount(0);
  await expect(none).toHaveCount(0);
  await phone.change((s) => (s.laptop.folders = []));
  await expect(none).toContainText("open Settings → Phones there");
  await expect(choice).toHaveCount(0);

  const garden = { id: "g1", label: "<b>Garden</b>" };
  await phone.change(
    (s) => (s.laptop.folders = [garden, { id: "g2", label: "Trip" }]),
  );
  await expect(none).toHaveCount(0);
  await expect(choice.locator("option")).toHaveText([
    "None",
    "<b>Garden</b>",
    "Trip",
  ]);
  await expect(choice).toHaveValue("");
  await choice.selectOption("g1");
  await expect(choice).toHaveAccessibleDescription(
    "studio reads “<b>Garden</b>” for this message only. All phones paired with it can read the answer.",
  );
  // Nothing was sent, so the choice stays, also after a look elsewhere.
  phone.refuse.companion_send = "folders-unavailable";
  await box.fill("Who leads?");
  await send.click();
  await expect(page.getByRole("alert")).toContainText(
    "The model on studio can’t read folders.",
  );
  await page.getByRole("button", { name: /Plan the week/ }).click();
  await expect(choice).toHaveCount(0);
  await button(page, "Tasks on studio").click();
  await expect(choice).toHaveValue("g1");

  // Taken away on the laptop. It is never sent without the folder instead.
  phone.refuse.companion_send = "forbidden";
  phone.before.companion_send = () => {
    phone.status.laptop.folders = [{ id: "g2", label: "Trip" }];
  };
  await send.click();
  await phone.change(() => {});
  const gone = page.getByRole("alert");
  await expect(gone).toHaveCount(1);
  await expect(gone).toContainText(
    "studio doesn’t let this phone ask about that folder now.",
  );
  await expect(choice.locator("option:checked")).toHaveText(
    "<b>Garden</b> (not allowed now)",
  );
  await expect(send).toBeDisabled();
  await expect(box).toHaveValue("Who leads?");
  // Allowed there again, then taken away once more.
  const trip = { id: "g2", label: "Trip" };
  await phone.change((s) => (s.laptop.folders = [garden, trip]));
  await expect(gone).toHaveCount(0);
  await expect(send).toBeEnabled();
  await phone.change((s) => (s.laptop.folders = [trip]));
  await expect(gone).toHaveCount(1);
  await expect(send).toBeDisabled();
  await choice.selectOption("Trip");
  await expect(gone).toHaveCount(0);
  await expect(choice.locator("option")).toHaveText(["None", "Trip"]);

  phone.refuse = {};
  phone.before = {};
  phone.answers.companion_send = { task: "t1", changed: false };
  await send.click();
  await expect
    .poll(() => phone.commands("companion_send").at(-1)?.args)
    .toEqual({ text: "Who leads?", after: null, folder: "g2" });
  await expect(
    page.getByRole("heading", { name: "Plan the week" }),
  ).toBeFocused();
  await button(page, "Tasks on studio").click();
  await expect(choice).toHaveValue("");
  await expect(box).toHaveValue("");
});

test("no folder's name outlives the pairing", async ({ page }) => {
  const phone = new Phone(page);
  phone.status.laptop = view({ folders: [{ id: "g1", label: "Garden" }] });
  await phone.openLaptop();
  const box = page.getByRole("textbox", { name: "Ask studio" });
  const choice = page.getByRole("combobox", { name: "Folder" });
  await box.fill("Who leads?");
  await choice.selectOption("g1");
  await phone.change((s) => (s.laptop = view({ connection: "removed" })));
  await expect(choice).toHaveCount(0);
  await phone.change((s) => (s.laptop = view({ folders: [] })));
  // The message is the user's own. It isn't sent without the folder.
  await expect(box).toHaveValue("Who leads?");
  await expect(choice.locator("option")).toHaveText([
    "None",
    "That folder (not allowed now)",
  ]);
  await expect(button(page, "Send to studio")).toBeDisabled();
});

test("says in plain words what a tool did", async ({ page }) => {
  const phone = new Phone(page);
  const tool = (name: string, more = {}) =>
    message(`${name}${JSON.stringify(more)}`, "tool", "", {
      tool: name,
      ...more,
    });
  phone.conversations.t1.messages = [
    tool("read_file", { sources: ["a.md"] }),
    tool("read_file", { failed: true }),
    tool("search_files", { sources: ["a.md", "b.md"] }),
    tool("search_files"),
    tool("list_files"),
    tool("write_note"),
    tool("write_note", { failed: true }),
    tool("water_plants"),
    tool("water_plants", { failed: true }),
  ];
  phone.status.laptop = view();
  await phone.openLaptop();
  await page.getByRole("button", { name: /^Plan the week/ }).click();
  const steps = page
    .getByRole("region", { name: "Conversation on studio" })
    .locator(".host-note");
  await expect(steps).toHaveText([
    "Read a.md on studio",
    "Couldn’t read a file on studio",
    "Searched the files on studio: a.md, b.md",
    "Searched the files on studio",
    "Listed the files on studio",
    "Saved a note on studio",
    "No note was saved on studio",
    "Used the tool water_plants on studio",
    "The tool water_plants failed on studio",
  ]);
});

// What iOS uses for body text: the usual size, the largest one without the
// accessibility sizes, and the smallest and the largest of those.
for (const size of [17, 23, 28, 53])
  test(`everything fits when body text is ${size}px`, async ({ page }) => {
    const phone = new Phone(page);
    await page.setViewportSize({ width: 375, height: 667 });
    const fits = async () => {
      const problems = () =>
        page.evaluate(() => {
          const found: string[] = [];
          const top = document.querySelector("dialog[open]") ?? document.body;
          for (const e of top.querySelectorAll<HTMLElement>("*")) {
            const box = e.getBoundingClientRect();
            const style = getComputedStyle(e);
            if (box.width < 2 || style.visibility === "hidden") continue;
            if (e.matches(".spark") || e.closest(".sidebar, .visually-hidden"))
              if (!e.closest(".history-open .sidebar")) continue;
            const name = `${e.tagName} "${e.textContent?.slice(0, 20)}"`;
            if (box.left < -1 || box.right > innerWidth + 1)
              found.push(`${name} is off the screen`);
            if (!e.matches("button, label, p, h1, h2, strong, small")) continue;
            if (e.scrollWidth > e.clientWidth + 1 && style.display !== "inline")
              found.push(`${name} is cut off`);
          }
          for (const e of top.querySelectorAll(
            "input:not([type=radio], [type=checkbox]), textarea, select",
          ))
            if (parseFloat(getComputedStyle(e).fontSize) < 16)
              found.push(`${e.outerHTML} makes iOS zoom`);
          return found;
        });
      // Polled, since the drawer slides in.
      await expect.poll(problems).toEqual([]);
    };
    await phone.open();
    await page.addStyleTag({ content: `:root { font-size: ${size}px; }` });
    const intro = page.locator(".welcome > p");
    await expect(intro).toHaveCSS("font-size", `${14 + size - 17}px`);
    await fits();
    await button(page, "Toggle conversation history").click();
    await fits();
    await page.keyboard.press("Escape");
    await button(page, "Settings").last().click();
    await fits();
    await button(page, "Save settings").click({ trial: true });
    await page.keyboard.press("Escape");
    await page.getByRole("radio", { name: "On my laptop" }).check();
    await fits();
    await button(page, "Pair with this code").scrollIntoViewIfNeeded();
    await expect(button(page, "Pair with this code")).toBeInViewport();
    await phone.change((s) => {
      s.laptop = view({ folders: [{ id: "g1", label: "Garden" }] });
    });
    await page.getByRole("combobox", { name: "Folder" }).selectOption("g1");
    await fits();
    await page.getByRole("button", { name: /^Plan the week/ }).click();
    await expect(page.getByText("Monday")).toBeInViewport();
    await fits();
    await button(page, "Stop on studio").click({ trial: true });
  });

test("a folder with a long name fits at twice the text size", async ({
  page,
}) => {
  // The page zoomed to 200%: half as wide.
  await page.setViewportSize({ width: 195, height: 844 });
  const phone = new Phone(page);
  const label = `Plans for the garden and the shed ${"x".repeat(80)}`;
  phone.status.laptop = view({ folders: [{ id: "g1", label }] });
  await phone.openLaptop();
  const choice = page.getByRole("combobox", { name: "Folder" });
  const send = button(page, "Send to studio");
  await page.getByRole("textbox", { name: "Ask studio" }).fill("Who leads?");
  const fits = async () => {
    for (const part of [choice, send]) {
      const box = (await part.boundingBox())!;
      expect(box.x).toBeGreaterThanOrEqual(0);
      expect(box.x + box.width).toBeLessThanOrEqual(195);
      expect(box.height).toBeGreaterThanOrEqual(44);
    }
    const wide = await page
      .locator(".companion-body")
      .evaluate((body) => body.scrollWidth - body.clientWidth);
    expect(wide).toBeLessThanOrEqual(0);
  };
  await choice.selectOption("g1");
  await fits();
  await phone.change((s) => (s.laptop.folders = []));
  await expect(page.getByRole("alert")).toBeVisible();
  await fits();
  await choice.selectOption("None");
  await expect(page.getByText(/may not ask about any folder/)).toBeVisible();
});

test("an unanswered message keeps its folder", async ({ page }) => {
  const phone = new Phone(page);
  phone.status.laptop = view({
    folders: [{ id: "g1", label: "Garden" }],
    unanswered: {
      id: "op",
      task: null,
      decision: null,
      text: "Who leads?",
      conversation: null,
      folder: "g1",
      delivery: "not-sent",
    },
  });
  phone.refuse.companion_send_again = "forbidden";
  await phone.openLaptop();
  await expect(page.getByText("Folder: Garden")).toBeVisible();
  await button(page, "Send again").click();
  await expect(page.getByRole("alert")).toContainText(
    "ask about that folder now",
  );
  await phone.change((s) => (s.laptop.folders = []));
  await expect(
    page.getByText("It has a folder that this phone may not ask about now."),
  ).toBeVisible();
  await button(page, "Don’t send").click();
  await phone.change((s) => (s.laptop.unanswered = null));
  const box = page.getByRole("textbox", { name: "Ask studio" });
  const choice = page.getByRole("combobox", { name: "Folder" });
  await expect(box).toHaveValue("Who leads?");
  await expect(choice.locator("option:checked")).toHaveText(
    "That folder (not allowed now)",
  );
  await expect(button(page, "Send to studio")).toBeDisabled();
  // The words are kept without the folder, if the user wants that.
  await choice.selectOption("None");
  await expect(choice).toHaveCount(0);
  await expect(button(page, "Send to studio")).toBeEnabled();
});

test("shows nothing that the laptop took back", async ({ page }) => {
  const phone = new Phone(page);
  // The step that called the tool. It said nothing and wasn't interrupted.
  phone.conversations.t1.messages.splice(
    1,
    0,
    message("m0", "assistant", "", { interrupted: true }),
  );
  phone.status.laptop = view();
  await phone.openLaptop();
  await page.getByRole("button", { name: /Plan the week/ }).click();
  const talk = page.getByRole("region", { name: "Conversation on studio" });
  await expect(talk).toContainText("a.md");
  await expect(talk).toContainText("Monday: rest");
  const answer = (text: string) =>
    phone.change((s) => {
      const [, , file, last] = s.laptop.task.messages;
      delete file.sources;
      last.text = text;
    });
  await answer("");
  await expect(talk).toContainText("Thinking…");
  await expect(talk).not.toContainText("a.md");
  await expect(talk).not.toContainText("Monday");
  await answer("This answer was stopped.");
  await phone.change((s) => (s.laptop.task.state = "failed"));
  await expect(talk).toContainText("This answer was stopped.");
  await expect(talk.getByText("Response interrupted")).toHaveCount(1);
  await expect(talk.getByRole("article")).toHaveCount(2);
  await expect(talk).toContainText("Read a file on studio");
  await expect(page.locator("body")).not.toContainText("Monday");
});

test("says what has to happen on the laptop, without offering it here", async ({
  page,
}) => {
  const phone = new Phone(page);
  const note = {
    id: "a1",
    kind: "write-note",
    state: "pending",
    target: "week.md",
    content: "Rest on Monday",
    replacesFile: true,
    withoutReading: false,
    unrequested: true,
    readFiles: ["a.md", "b.md"],
    laptopOnly: "replaces-file",
  };
  phone.status.laptop = view({
    tasks: [
      summary("t1", "Write it down", "waiting-for-approval"),
      summary("t3", "Lost track", "interrupted", { needsReview: true }),
      summary("t4", "Very long", "completed"),
    ],
  });
  phone.conversations = {
    t1: {
      messages: [
        message("m1", "user", "Write"),
        message("m2", "assistant", "", { interrupted: true }),
      ],
      approvals: [note],
    },
    t3: { messages: [message("m1", "user", "Write")], approvals: [note] },
  };
  await phone.openLaptop();
  await page.getByRole("button", { name: /Write it down/ }).click();
  const card = page.getByRole("region", { name: "Approve this on studio" });
  await expect(card).toContainText("replace a file");
  await expect(card).toContainText("Rest on Monday");
  await expect(card).toContainText(
    "The last message doesn’t clearly ask for a note.",
  );
  await expect(card).toContainText("Written after reading a.md and b.md.");
  await expect(page.getByText("Thinking…")).toHaveCount(0);
  await expect(page.getByText("Response interrupted")).toHaveCount(0);
  await expect(card.getByRole("button")).toHaveCount(0);
  await button(page, "Tasks on studio").click();
  await page.getByRole("button", { name: /Lost track/ }).click();
  await expect(page.getByText(/Check this on studio/)).toBeVisible();
  await expect(card).toHaveCount(0);
  await expect(button(page, "Stop on studio")).toHaveCount(0);
  await button(page, "Tasks on studio").click();
  await page.getByRole("button", { name: /Very long/ }).click();
  await phone.change((s) => (s.laptop.notShown = "too-long"));
  await expect(page.getByText(/too long for the phone/)).toBeVisible();
});

const waitingNote = {
  id: "a1",
  kind: "write-note",
  state: "pending",
  target: "lead.md",
  content: `Robin leads.\n${"A line of the note.\n".repeat(80)}The end.`,
  replacesFile: false,
  withoutReading: true,
  unrequested: true,
  readFiles: ["team.md", "a.md", "b.md", "c.md", "d.md"],
  laptopOnly: null as string | null,
  binding: "b1",
};
async function openReview(phone: Phone) {
  const { page } = phone;
  phone.status.laptop = view({
    tasks: [summary("t1", "Write it down", "waiting-for-approval")],
  });
  phone.conversations = {
    t1: {
      folder: "Project (in Work)",
      messages: [message("m1", "user", "Write")],
      approvals: [{ ...waitingNote }],
    },
  };
  phone.answers.companion_review = {
    id: "r1",
    task: "t1",
    laptop: "studio",
    folder: "Project (in Work)",
    approval: { ...waitingNote },
    question: "Create “lead.md” in “Project (in Work)” on “studio”",
    hiddenCharacters: false,
  };
  await phone.openLaptop();
  await page.getByRole("button", { name: /Write it down/ }).click();
  await button(page, "Read the note").click();
  await expect(
    page.getByRole("heading", { name: "Create this note?" }),
  ).toBeFocused();
}

test("shows the whole note before asking, and approves what it showed", async ({
  page,
}) => {
  const phone = new Phone(page);
  await openReview(phone);
  expect(phone.commands("companion_review")).toEqual([
    { command: "companion_review", args: { approval: "a1" } },
  ]);
  const screen = page.locator(".note-review");
  for (const text of [
    "lead.md",
    "Project (in Work)",
    "studio",
    "Robin leads.",
    "The last message doesn’t clearly ask for a note.",
    "Written after reading team.md, a.md, b.md, c.md and d.md.",
    "Written without reading any file in the folder.",
  ])
    await expect(screen).toContainText(text);
  // The buttons come after the end of the note, which has no box of its own.
  const approve = button(page, "Approve");
  await expect(approve).not.toBeInViewport();
  // Warnings come first, so they are on the screen even with very large text.
  await screen.evaluate((el) => (el.style.zoom = "2.2"));
  await page.locator(".note-review").evaluate((el) => el.scrollTo(0, 0));
  for (const warning of await screen.locator(".approval-warning").all())
    await expect(warning).toBeInViewport({ ratio: 1 });
  await expect(approve).not.toBeInViewport();
  await screen.evaluate((el) => (el.style.zoom = ""));
  const note = screen.locator("pre");
  expect(
    await note.evaluate((el) => el.scrollHeight - el.clientHeight),
  ).toBeLessThanOrEqual(0);
  // Each way the question can end is told, and none approves anything.
  for (const [problem, text] of [
    ["cancelled", /You didn’t confirm it/],
    ["not-recognized", /recognized you/],
    ["locked-out", /too many wrong tries/],
    ["no-passcode", /needs a phone with a passcode/],
    ["approval-key-gone", /key for approving is gone/],
    ["busy", /^studio is working on another task. Nothing was decided/],
  ] as const) {
    phone.refuse.companion_approve = problem;
    await approve.click();
    await expect(page.getByRole("alert")).toHaveText(text);
  }
  delete phone.refuse.companion_approve;
  await approve.click();
  await expect(
    page.getByRole("heading", { name: "Write it down" }),
  ).toBeFocused();
  const asked = phone.commands("companion_approve");
  expect(asked).toHaveLength(7);
  expect(asked[6].args).toEqual({ review: "r1" });
  expect(phone.commands("companion_end_review")).toHaveLength(1);
});

test("a note that changed on the laptop can't be approved from the old screen", async ({
  page,
}) => {
  const phone = new Phone(page);
  await openReview(phone);
  const screen = page.locator(".note-review");
  // More of the conversation changes nothing about the note.
  await phone.change((s) =>
    s.laptop.task.messages.push(message("m2", "assistant", "Soon")),
  );
  await expect(button(page, "Approve")).toBeEnabled();
  await phone.change((s) => (s.laptop.live = false));
  await expect(button(page, "Approve")).toBeDisabled();
  await phone.change((s) => {
    s.laptop.live = true;
    s.laptop.task.approvals[0].content = "Someone else leads.";
  });
  await expect(page.getByRole("alert")).toHaveText(/This note has changed/);
  await expect(screen).toContainText("Robin leads.");
  await expect(screen).not.toContainText("Someone else leads.");
  await expect(button(page, "Approve")).toHaveCount(0);
  await expect(button(page, "Don’t create it")).toHaveCount(0);
  await phone.change((s) => (s.laptop.task.approvals[0].state = "denied"));
  await expect(page.getByRole("alert")).toHaveText(/already decided/);
  await button(page, "Back to the task").click();
  await expect(
    page.getByRole("heading", { name: "Write it down" }),
  ).toBeVisible();
  expect(phone.commands("companion_approve")).toHaveLength(0);
});

test("a note is refused without Face ID, and hidden characters are named", async ({
  page,
}) => {
  const phone = new Phone(page);
  await openReview(phone);
  await expect(page.getByText(/can’t be seen/)).toHaveCount(0);
  await button(page, "Back to the task").click();
  phone.answers.companion_review = {
    ...(phone.answers.companion_review as object),
    id: "r2",
    hiddenCharacters: true,
  };
  await button(page, "Read the note").click();
  await expect(page.getByText(/can’t be seen/)).toBeVisible();
  await button(page, "Don’t create it").click();
  await expect(
    page.getByRole("heading", { name: "Write it down" }),
  ).toBeVisible();
  expect(phone.commands("companion_deny").map((c) => c.args)).toEqual([
    { approval: "a1", binding: "b1" },
  ]);
  expect(phone.commands("companion_approve")).toHaveLength(0);
});

test("sets up approving by comparing digits on both devices", async ({
  page,
}) => {
  const phone = new Phone(page);
  await page.clock.install();
  phone.status.laptop = view({ approving: { state: "off" } });
  await phone.openLaptop();
  const section = page.getByRole("region", { name: "Approving notes" });
  await expect(section).toContainText("can’t approve notes yet");
  phone.refuse.companion_set_up_approving = "cancelled";
  await button(page, "Set up approving").click();
  await expect(section.getByRole("alert")).toHaveText(/You didn’t confirm/);
  phone.refuse.companion_set_up_approving = "key-waiting";
  await button(page, "Set up approving").click();
  await expect(section.getByRole("alert")).toHaveText(
    /^studio already has .* Refuse or dismiss it there.* or wait five minutes/,
  );
  delete phone.refuse.companion_set_up_approving;
  await button(page, "Set up approving").click();
  await phone.change(
    (s) => (s.laptop.approving = { state: "waiting", digits: "123456" }),
  );
  await expect(section).toContainText("Compare numbers…");
  await expect(section).toContainText("123 456");
  await expect(button(page, "Set up approving")).toHaveCount(0);
  await expect(button(page, "Renew this phone’s key")).toBeDisabled();
  await phone.change((s) => (s.laptop.approving.digits = null));
  await expect(section).toContainText("still waits…");
  await expect(section).not.toContainText("123 456");
  // It asks what became of it, for as long as it waits.
  const asked = phone.commands("companion_approving").length;
  await page.clock.runFor(3_100);
  await expect
    .poll(() => phone.commands("companion_approving").length)
    .toBeGreaterThan(asked);
  await phone.change((s) => (s.laptop.approving = { state: "off" }));
  await expect(section).toContainText("Nobody answered on studio in time");
  for (const [state, text, again] of [
    ["other", "this app didn’t send it", 0],
    ["refused", "It wasn’t allowed on studio", 1],
    ["key-gone", "key for approving is gone", 1],
    ["allowed", "can approve new notes on studio", 0],
  ] as const) {
    await phone.change((s) => (s.laptop.approving = { state }));
    await expect(section).toContainText(text);
    await expect(button(page, "Set up approving")).toHaveCount(again);
  }
});

test("a note this phone may not approve can be refused, or approving set up", async ({
  page,
}) => {
  const phone = new Phone(page);
  phone.status.laptop = view({
    tasks: [summary("t1", "Write it down", "waiting-for-approval")],
    approving: { state: "off" },
    canDeny: ["a1"],
  });
  phone.conversations = {
    t1: {
      messages: [message("m1", "user", "Write")],
      approvals: [{ ...waitingNote, laptopOnly: "not-allowed" }],
    },
  };
  await phone.openLaptop();
  await page.getByRole("button", { name: /Write it down/ }).click();
  await expect(button(page, "Read the note")).toHaveCount(0);
  await expect(button(page, "Set up approving")).toBeVisible();
  await button(page, "Don’t create it").click();
  await expect
    .poll(() => phone.commands("companion_deny").map((c) => c.args))
    .toEqual([{ approval: "a1", binding: "b1" }]);
  await phone.change((s) => (s.laptop.canDeny = []));
  await expect(button(page, "Don’t create it")).toHaveCount(0);
});

test("a decision without an answer is not offered to be sent again", async ({
  page,
}) => {
  const phone = new Phone(page);
  phone.status.laptop = view({
    unanswered: {
      id: "o1",
      task: "t1",
      decision: "approve",
      text: null,
      continueTask: null,
      delivery: "not-sent",
    },
  });
  await phone.openLaptop();
  await expect(page.getByText(/the note still waits/)).toBeVisible();
  await expect(button(page, "Send again")).toHaveCount(0);
  await button(page, "OK").click();
  await expect.poll(() => phone.commands("companion_dismiss").length).toBe(1);
});

test("each problem with the laptop says what to do", async ({ page }) => {
  const phone = new Phone(page);
  phone.status.laptop = view({ tasks: [] });
  await phone.openLaptop();
  for (const [connection, text, pairAgain] of [
    ["connecting", "Connecting to studio…", false],
    ["unreachable", "Can’t reach studio.", false],
    ["other-account", "Tailscale with another account", false],
    ["update-phone", "Update Flare Desk on this phone.", false],
    ["update-laptop", "Update Flare Desk on studio.", false],
    ["not-the-laptop", "This is not the laptop you paired with.", true],
    ["pair-again", "studio doesn’t know this phone", true],
    ["removed", "This phone was removed from studio.", true],
  ] as const) {
    await phone.change((s) => (s.laptop.connection = connection));
    await expect(page.getByRole("status").first()).toContainText(text);
    await expect(button(page, "Pair with this code")).toHaveCount(
      pairAgain ? 1 : 0,
    );
  }
});

test("losing the laptop closes the open task, and forgetting it says what is left", async ({
  page,
}) => {
  const phone = new Phone(page);
  phone.status.laptop = view();
  await phone.openLaptop();
  await page.getByRole("button", { name: /Plan the week/ }).click();
  await expect(page.getByText("Monday: rest")).toBeVisible();
  await phone.change((s) => {
    s.laptop = view({ connection: "removed", tasks: [], updatedAt: null });
  });
  await expect(page.getByText("Monday: rest")).toHaveCount(0);
  await expect(
    page.getByText("This phone was removed from studio."),
  ).toBeVisible();

  await phone.change((s) => (s.laptop = view()));
  await button(page, "Forget this laptop…").click();
  await expect(button(page, "Keep it")).toBeFocused();
  await button(page, "Keep it").click();
  await button(page, "Forget this laptop…").click();
  phone.refuse.companion_forget = "key";
  await button(page, "Forget studio").click();
  await expect(page.getByRole("alert")).toContainText("key can’t be used");
  phone.refuse = {};
  await button(page, "Forget studio").click();
  await expect.poll(() => phone.commands("companion_forget").length).toBe(2);
  await phone.change((s) => {
    s.laptop = null;
    s.notice = { kind: "still-listed", laptop: "studio" };
  });
  await expect(page.getByText(/still lists this phone/)).toBeVisible();
  await expect(button(page, "Pair with this code")).toBeVisible();
  // Only a debug app on an iPhone answers that call.
  await expect(page.getByRole("button", { name: /^Debug/ })).toHaveCount(0);
});

test("the phone's key is renewed, and a lost answer asks nothing of the user", async ({
  page,
}) => {
  const phone = new Phone(page);
  phone.status.laptop = view();
  await phone.openLaptop();
  const renew = button(page, "Renew this phone’s key");
  phone.refuse.companion_renew = "unavailable";
  await renew.click();
  await expect(page.getByRole("alert")).toContainText("Something went wrong");
  phone.refuse.companion_renew = "approval-waiting";
  await renew.click();
  await expect(page.getByRole("alert")).toContainText(
    "approve notes on studio.",
  );
  phone.refuse.companion_renew = "unanswered";
  await renew.click();
  await expect(page.getByRole("alert")).toHaveCount(0);
  await phone.change((s) => (s.laptop.renewing = true));
  const waiting = page.getByText(
    /studio hasn’t confirmed this phone’s new key/,
  );
  await expect(waiting).toBeVisible();
  await expect(renew).toBeDisabled();
  await expect(button(page, "Pair with this code")).toHaveCount(0);

  phone.refuse = {};
  await phone.change((s) => (s.laptop.renewing = false));
  await expect(waiting).toHaveCount(0);
  await renew.click();
  await expect(page.getByText("This phone has a new key.")).toBeVisible();
  expect(phone.commands("companion_renew")).toHaveLength(4);
  await phone.change((s) => (s.laptop.connection = "unreachable"));
  await expect(renew).toBeDisabled();
});

test("a debug app shows what became of the key while the phone was locked", async ({
  page,
}) => {
  const phone = new Phone(page);
  phone.answers.lock_test_report = {
    verdict: "ready",
    whileLocked: 0,
    error: null,
  };
  await phone.openLaptop();
  const report = (
    verdict: string,
    whileLocked: number,
    error: string | null = null,
  ) => (phone.answers.lock_test_report = { verdict, whileLocked, error });
  const start = button(page, "Debug: test the key while locked");
  report("running", 0);
  await start.click();
  await expect(page.getByText(/Lock the phone now/)).toBeVisible();
  await expect(start).toBeDisabled();
  report("refused", 12);
  await expect(page.getByText(/As it should be: .*12 tries/)).toBeVisible();
  for (const [verdict, text] of [
    ["signed", /Wrong: the key could be used .*1 try /],
    ["failed", /Wrong: The key is missing/],
    ["not-locked", /Not tested/],
  ] as const) {
    report("running", 0);
    await start.click();
    await expect(start).toBeDisabled();
    report(verdict, 1, verdict === "failed" ? "The key is missing." : null);
    await expect(page.getByText(text)).toBeVisible();
  }
  expect(phone.commands("lock_test_start")).toHaveLength(4);
});

test("a finished key test isn't read again until the next one starts", async ({
  page,
}) => {
  const phone = new Phone(page);
  const report = (verdict: string) =>
    (phone.answers.lock_test_report = {
      verdict,
      whileLocked: 12,
      error: null,
    });
  report("ready");
  await phone.openLaptop();
  const start = button(page, "Debug: test the key while locked");
  report("running");
  await start.click();
  await expect(start).toBeDisabled();
  // A read after the one that told the result gets a late answer, from when the
  // next test already runs.
  let release = () => {};
  const late = new Promise<void>((resolve) => (release = resolve));
  let reads = 0;
  phone.before.lock_test_report = () => {
    if (++reads > 1) return late;
  };
  report("refused");
  await expect(page.getByText(/As it should be/)).toBeVisible();
  await page.waitForTimeout(1_500);
  report("running");
  release();
  await page.waitForTimeout(200);
  await expect(page.getByText(/As it should be/)).toBeVisible();
  await expect(start).toBeEnabled();
  expect(reads).toBe(1);
});

test("a debug app tests an approval key, and says if the app was left", async ({
  page,
}) => {
  const phone = new Phone(page);
  phone.answers.lock_test_report = {
    verdict: "ready",
    whileLocked: 0,
    error: null,
  };
  await phone.openLaptop();
  const test = button(page, "Debug: test an approval key");
  await test.click();
  await expect(
    page.getByText(/As it should be: the key signed .* stayed open/),
  ).toBeVisible();
  phone.before.approval_key_test = () =>
    page.evaluate(() => {
      for (const state of ["hidden", "visible"]) {
        Object.defineProperty(document, "visibilityState", {
          value: state,
          configurable: true,
        });
        document.dispatchEvent(new Event("visibilitychange"));
      }
    });
  await test.click();
  await expect(
    page.getByText(/key signed once.* counted as left/),
  ).toBeVisible();
  phone.before = {};
  phone.refuse.approval_key_test = "The question was closed.";
  await test.click();
  await expect(
    page.getByText(/^Not signed: The question was closed\. .*stayed open/),
  ).toBeVisible();
  await expect(test).toBeEnabled();
});

test("work on the phone stays apart, and the background lets go", async ({
  page,
}) => {
  const phone = new Phone(page);
  phone.status.laptop = view();
  await phone.openLaptop();
  await expect(page.getByLabel("Message Flare")).toHaveCount(0);
  await button(page, "New conversation").click();
  await expect(
    page.getByRole("radio", { name: "On this phone" }),
  ).toBeChecked();
  await expect(page.getByLabel("Message Flare")).toBeVisible();
  await expect(page.getByText("Plan the week")).toHaveCount(0);

  const visibility = (state: string) =>
    page.evaluate((state) => {
      Object.defineProperty(document, "visibilityState", {
        value: state,
        configurable: true,
      });
      document.dispatchEvent(new Event("visibilitychange"));
    }, state);
  await visibility("hidden");
  await expect
    .poll(() => phone.commands("companion_background").length)
    .toBe(1);
  expect(phone.commands("companion_foreground")).toHaveLength(0);
  await visibility("visible");
  await expect
    .poll(() => phone.commands("companion_foreground").length)
    .toBe(1);
});

test("an app without it shows nothing about a laptop", async ({ page }) => {
  const phone = new Phone(page);
  phone.refuse.companion_status = "Command companion_status not found";
  await phone.open();
  await expect(page.getByLabel("Message Flare")).toBeVisible();
  await expect(page.getByRole("radio")).toHaveCount(0);
  await expect(page.getByRole("alert")).toHaveCount(0);
});
