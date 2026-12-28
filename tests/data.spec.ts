import { test, expect, type Page } from "@playwright/test";

const settings = {
  endpoint: "http://127.0.0.1:8080",
  model: "flare-local",
  systemPrompt: "Helpful",
  runtime: "http",
};
/** Stands in for the Rust host, which opens the dialogs and owns the rules. */
async function openSettings(
  page: Page,
  reply: (command: string, args: any) => unknown,
) {
  const calls: { command: string; args: any }[] = [];
  const conversations: unknown[] = [];
  await page.route("**/v1/models", (route) =>
    route.fulfill({ json: { data: [{ id: "flare-local" }] } }),
  );
  await page.exposeFunction("nativeCommand", async (command: string, args) => {
    if (command === "desk_initialize" || command === "desk_snapshot")
      return {
        version: 1,
        deviceId: "desktop",
        conversations,
        tasks: [],
        settings,
      };
    if (command === "desk_models") return { models: [], freeBytes: 1 };
    // Asked on load and whenever the model settings change; not a user action.
    if (command === "desk_capabilities")
      return {
        version: 1,
        provider: "flare-http",
        incremental: true,
        cancellation: "unconfirmed",
        contextTokens: null,
        tools: true,
      };
    if (command === "phones_status" || command === "gmail_status") return null;
    if (command.startsWith("plugin:event|") || command === "desk_appearance")
      return;
    calls.push({ command, args });
    return reply(command, args);
  });
  await page.addInitScript(() =>
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: {
        transformCallback: () => 1,
        invoke: (command: string, args: unknown) =>
          (window as any).nativeCommand(command, args ?? {}),
      },
      __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} },
    }),
  );
  await page.goto("/");
  await page.getByRole("button", { name: "Settings v0.1" }).click();
  return { calls, conversations };
}
const section = (page: Page) =>
  page.getByRole("dialog").getByRole("region", { name: "Your data" });

test("exports and imports the history, and says what an import left out", async ({
  page,
}) => {
  let cancelled = true;
  const host = await openSettings(page, (command) => {
    if (command === "desk_export") return !cancelled;
    if (cancelled) return null;
    host.conversations.push({
      id: "restored",
      title: "Restored chat",
      updatedAt: 1,
      messages: [{ id: "m", role: "user", content: "Hello" }],
    });
    return { added: 1, unchanged: 2, kept: 1, deleted: 1, interrupted: 1 };
  });
  const status = section(page).getByRole("status").first();
  // Closing the file dialog claims nothing.
  await section(page).getByRole("button", { name: "Export…" }).click();
  await section(page).getByRole("button", { name: "Import…" }).click();
  await expect.poll(() => host.calls.length).toBe(2);
  await expect(status).toBeEmpty();
  cancelled = false;
  await section(page).getByRole("button", { name: "Export…" }).click();
  await expect(status).toHaveText("Your history was saved.");
  await section(page).getByRole("button", { name: "Import…" }).click();
  await expect(status).toHaveText(
    "Added 1 conversation. 2 conversations were already here. 1 conversation differs from the file; the version here was kept. 1 conversation you deleted here was not restored. 1 unfinished task was stopped; retry to start again.",
  );
  // The page never tells the host which file to use.
  expect(host.calls.map((call) => call.args)).toEqual([{}, {}, {}, {}]);
  await page.getByRole("button", { name: "Close settings" }).click();
  await expect(
    page.getByRole("button", { name: "Restored chat", exact: true }),
  ).toBeVisible();
});

test("a refused import explains why and allows another try", async ({
  page,
}) => {
  await openSettings(page, () => {
    throw "This file was made by a newer Flare Desk.";
  });
  await section(page).getByRole("button", { name: "Import…" }).click();
  await expect(section(page).getByRole("alert")).toHaveText(/newer Flare Desk/);
  await expect(
    section(page).getByRole("button", { name: "Import…" }),
  ).toBeEnabled();
});

test("shows the whole diagnostic report and saves exactly that", async ({
  page,
}) => {
  const report = '{\n  "app": { "version": "0.1.0" },\n  "tasks": 3\n}';
  let made = 0;
  let disk = "full";
  let close = (_: boolean) => {};
  const host = await openSettings(page, (command) => {
    if (command === "desk_diagnostics") {
      made++;
      return report;
    }
    if (disk === "asking") return new Promise((resolve) => (close = resolve));
    if (disk === "full") throw "The file couldn't be saved.";
    return true;
  });
  // Nothing is collected until the user opens it.
  expect(host.calls).toEqual([]);
  await section(page).getByText("Diagnostic report", { exact: true }).click();
  await expect(
    section(page).getByLabel("Diagnostic report contents"),
  ).toHaveText(report);
  const save = section(page).getByRole("button", { name: "Save this report…" });
  await save.click();
  await expect(section(page).getByRole("alert")).toContainText("saved");
  // Not again while the user chooses where to save it.
  disk = "asking";
  const before = host.calls.length;
  await save.dblclick();
  await expect(save).toBeDisabled();
  expect(host.calls).toHaveLength(before + 1);
  close(false);
  await expect(save).toBeEnabled();
  await expect(section(page).getByRole("alert")).toHaveCount(0);
  disk = "free";
  await save.click();
  await expect(section(page).getByText("The report was saved.")).toBeVisible();
  await expect(section(page).getByRole("alert")).toHaveCount(0);
  expect(host.calls.at(-1)).toEqual({
    command: "desk_save_diagnostics",
    args: { text: report },
  });
  expect(made).toBe(1);
});

test("the browser panel offers no export", async ({ page }) => {
  await page.goto("/");
  await page.getByRole("button", { name: "Settings v0.1" }).click();
  await expect(page.getByRole("dialog")).toBeVisible();
  await expect(section(page)).toHaveCount(0);
});
