import { test, expect, type Page } from "@playwright/test";

const total = 651_000_000;
const paths = { model: "/models/m.gguf", tokenizer: "/models/tokenizer.json" };
const damage = {
  message:
    "Qwen3 0.6B is damaged, so Flare won't use it: m.gguf doesn't match the original.",
  paths,
};

/** Stands in for the app's Rust host, which has its own tests for the files. */
class FakeHost {
  calls: string[] = [];
  repairError = "";
  settings: any = {
    endpoint: "http://127.0.0.1:8080",
    model: "Qwen3 0.6B",
    systemPrompt: "Helpful",
    runtime: "native",
    modelPath: paths.model,
    tokenizerPath: paths.tokenizer,
  };
  entry: any = {
    id: "qwen",
    name: "Qwen3 0.6B",
    summary: "Quick everyday chat.",
    goodFor: [],
    recommended: true,
    engine: { architecture: "qwen3", parameters: 6e8, quantization: "Q8_0" },
    model: { file: "m.gguf", url: "", bytes: total - 11e6, sha256: "" },
    tokenizer: { file: "tokenizer.json", url: "", bytes: 11e6, sha256: "" },
    installed: paths,
    damaged: null,
    download: null,
  };
  constructor(private page: Page) {}

  async open() {
    await this.page.exposeFunction("nativeCommand", (command: string, a: any) =>
      this.handle(command, a ?? {}),
    );
    await this.page.addInitScript(() => {
      const listeners: ((event: unknown) => void)[] = [];
      Object.assign(window, {
        isTauri: true,
        emitProgress: (payload: unknown) =>
          listeners.forEach((fn) =>
            fn({ event: "model-download", id: 0, payload }),
          ),
        __TAURI_INTERNALS__: {
          transformCallback: (fn: (event: unknown) => void) =>
            listeners.push(fn),
          invoke: (command: string, args: unknown) =>
            (window as any).nativeCommand(command, args),
        },
        __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} },
      });
    });
    await this.page.goto("/");
    await this.page.getByRole("button", { name: "Settings v0.1" }).click();
  }
  private handle(command: string, args: any) {
    if (command === "desk_initialize" || command === "desk_snapshot")
      return {
        version: 1,
        deviceId: "desktop",
        conversations: [],
        tasks: [],
        settings: this.settings,
      };
    if (command === "desk_models")
      return { models: [this.entry], freeBytes: 50e9 };
    // Asked on load and whenever the model settings change; not a user action.
    if (command === "desk_capabilities")
      return {
        version: 1,
        provider: "flare-native",
        incremental: true,
        cancellation: "confirmed",
        contextTokens: 2048,
        tools: true,
      };
    if (command.startsWith("plugin:event|")) return 1;
    if (command === "desk_appearance") return;
    // Asked when Settings opens; not a user action either.
    if (command === "phones_status" || command === "gmail_status") return null;
    this.calls.push(command);
    if (command === "desk_choose_file") return this.choose(args.part);
    if (command === "desk_use_file") return args.path;
    if (command === "desk_check_model")
      return { name: "Own", bytes: 1e9, contextTokens: 2048, threads: null };
    if (command === "desk_settings") this.settings = args.settings;
    if (command === "desk_repair_model" && this.repairError)
      throw this.repairError;
    if (command === "desk_delete_model")
      this.update({ installed: null, damaged: null });
  }
  /** What the user does when the host lets them choose a file. */
  choose: (part: string) => string | null | Promise<string | null> = () => null;
  update(change: object) {
    this.entry = { ...this.entry, ...change };
  }
  /** Reports progress the way the host does. */
  async emit(state: string, received = 0, message: string | null = null) {
    this.entry.download = {
      id: "qwen",
      state,
      received,
      total,
      bytesPerSec: 0,
      message,
    };
    await this.page.evaluate(
      (p) => (window as any).emitProgress(p),
      this.entry.download,
    );
  }
}

const row = (page: Page) => page.getByRole("dialog").getByRole("listitem");
const button = (page: Page, name: string) =>
  row(page).getByRole("button", { name });

test("verifying shows progress, can be stopped, and reports intact files", async ({
  page,
}) => {
  const host = new FakeHost(page);
  await host.open();
  await expect(row(page)).toContainText("In use");
  await button(page, "Verify").click();
  await expect.poll(() => host.calls).toEqual(["desk_verify_model"]);
  await host.emit("checking", total / 2);
  await expect(row(page).getByRole("progressbar")).toHaveAttribute(
    "aria-valuenow",
    "50",
  );
  await expect(row(page)).toContainText("Checking the files…");
  // Nothing else may touch the files meanwhile.
  await expect(row(page).getByRole("button")).toHaveText(["Stop checking"]);
  await button(page, "Stop checking").click();
  await expect.poll(() => host.calls).toContain("desk_stop_verify");
  await host.emit("cancelled");
  await expect(row(page)).toContainText("In use");
  await expect(row(page).getByRole("progressbar")).toHaveCount(0);

  await button(page, "Verify").click();
  await host.emit(
    "installed",
    total,
    "Verified: the files match the original.",
  );
  await expect(row(page).getByRole("status")).toHaveText(
    "Verified: the files match the original.",
  );
  await expect(row(page)).toContainText("In use");
});

test("a damaged model can't be used, and is replaced only on request", async ({
  page,
}) => {
  const host = new FakeHost(page);
  await host.open();
  await button(page, "Verify").click();
  host.update({ installed: null, damaged: damage });
  await host.emit("damaged", 0, damage.message);
  await expect(row(page).getByRole("alert")).toHaveText(damage.message);
  await expect(row(page)).not.toContainText("In use");
  await expect(button(page, "Use this model")).toHaveCount(0);
  expect(host.calls).toEqual(["desk_verify_model"]);

  await button(page, "Download again").click();
  await expect.poll(() => host.calls).toContain("desk_repair_model");
  host.update({ damaged: null });
  await host.emit("downloading", total / 4);
  await expect(button(page, "Pause")).toBeVisible();
  // The choice is kept, so the repaired model is in use again by itself.
  host.update({ installed: paths });
  await host.emit("installed", total);
  await expect(row(page)).toContainText("In use");
  expect(host.settings.modelPath).toBe(paths.model);
  expect(host.calls).not.toContain("desk_delete_model");
});

test("a repair that fails explains why and can be resumed", async ({
  page,
}) => {
  const host = new FakeHost(page);
  host.update({ installed: null, damaged: damage });
  await host.open();
  host.repairError = "Flare couldn't replace the damaged file.";
  await button(page, "Download again").click();
  await expect(
    page.getByRole("dialog").getByText(host.repairError),
  ).toBeVisible();
  await expect(row(page)).toContainText("is damaged");

  host.repairError = "";
  await button(page, "Download again").click();
  host.update({ damaged: null });
  await host.emit(
    "failed",
    11e6,
    "Flare lost its connection while downloading.",
  );
  await expect(row(page)).toContainText("lost its connection");
  await expect(row(page)).not.toContainText("is damaged");
  await expect(button(page, "Resume")).toBeEnabled();
});

test("deleting a damaged model stops pointing at it", async ({ page }) => {
  const host = new FakeHost(page);
  host.update({ installed: null, damaged: damage });
  await host.open();
  await button(page, "Delete Qwen3 0.6B").click();
  await button(page, "Delete").click();
  await expect.poll(() => host.calls).toContain("desk_delete_model");
  expect(host.settings.modelPath).toBeNull();
});

test("deleting a model keeps the user's own file selected", async ({
  page,
}) => {
  const host = new FakeHost(page);
  const own = {
    modelPath: "/Users/test/own.gguf",
    tokenizerPath: "/Users/test/tokenizer.json",
  };
  Object.assign(host.settings, own);
  await host.open();
  await button(page, "Delete Qwen3 0.6B").click();
  await button(page, "Delete").click();
  await expect.poll(() => host.calls).toContain("desk_delete_model");
  expect(host.settings).toMatchObject(own);
  expect(host.calls).not.toContain("desk_settings");
});

test("saving Settings keeps the model's name", async ({ page }) => {
  const host = new FakeHost(page);
  await host.open();
  const save = page.getByRole("button", { name: "Save settings" });
  await save.click();
  await expect.poll(() => host.calls).toContain("desk_settings");
  expect(host.settings.model).toBe("Qwen3 0.6B");

  // A file of the user's own has no other name than its own.
  host.settings = { ...host.settings, modelPath: "/Users/test/own.gguf" };
  host.calls = [];
  await page.reload();
  await page.getByRole("button", { name: "Settings v0.1" }).click();
  await save.click();
  await expect.poll(() => host.calls).toContain("desk_settings");
  expect(host.settings.model).toBe("own");
});

test("the host lets the user choose a model file of their own", async ({
  page,
}) => {
  const host = new FakeHost(page);
  await host.open();
  await page.getByText("Use your own model file").click();
  const field = page.locator(".native-model");
  const model = field.getByRole("button").nth(0);
  const said = field.getByRole("status");
  const before = await model.textContent();
  await model.click();
  await expect.poll(() => host.calls).toContain("desk_choose_file");
  await expect(model).toHaveText(before!);
  expect(host.calls).not.toContain("desk_use_file");
  // Neither can be asked for again while one is open.
  host.calls = [];
  let close = (_: null) => {};
  host.choose = () => new Promise((resolve) => (close = resolve));
  await model.dblclick();
  await expect(model).toBeDisabled();
  await expect(field.getByRole("button").nth(1)).toBeDisabled();
  expect(host.calls).toEqual(["desk_choose_file"]);
  close(null);
  await expect(model).toBeEnabled();
  await expect(said).toHaveText("");
  host.choose = () => {
    throw "Another window of Flare Desk is waiting for you.";
  };
  await model.click();
  await expect(said).toContainText("Another window");
  await expect(model).toBeEnabled();
  host.choose = (part) => `/Users/test/${part}.file`;
  await model.click();
  await expect(model).toHaveText("model.file");
  await field.getByRole("button").nth(1).click();
  await expect(said).toContainText("Ready: Own");
});
