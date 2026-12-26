import {
  test,
  expect,
  chromium,
  type BrowserContext,
  type Page,
  type Worker,
} from "@playwright/test";
import path from "node:path";
import { mkdtemp, rm } from "node:fs/promises";
import os from "node:os";
const extensionPath = path.resolve("dist-extension");
let browser: BrowserContext;
let panel: Page;
let source: Page;
let worker: Worker;
let extensionURL: string;
let profile: string;
const launch = () =>
  chromium.launchPersistentContext(profile, {
    channel: "chromium",
    headless: true,
    viewport: { width: 400, height: 850 },
    args: [
      `--disable-extensions-except=${extensionPath}`,
      `--load-extension=${extensionPath}`,
      // Lets a test press the toolbar button, and gives it a page that isn't on
      // localhost, where the extension always has access.
      "--enable-unsafe-extension-debugging",
      "--host-resolver-rules=MAP *.example.test 127.0.0.1",
    ],
  });
const models = { data: [{ id: "flare-local" }] };
test.beforeEach(async () => {
  profile = await mkdtemp(path.join(os.tmpdir(), "flare-extension-test-"));
  browser = await launch();
  worker =
    browser.serviceWorkers()[0] ??
    (await browser.waitForEvent("serviceworker"));
  extensionURL = `chrome-extension://${worker.url().split("/")[2]}/index.html`;
  await browser.route("**/v1/models", (route) =>
    route.fulfill({ json: models }),
  );
  await browser.route("http://localhost:1420/context-fixture*", (route) =>
    route.fulfill({
      contentType: "text/html",
      body: '<title>Test article</title><h1>A little clarity</h1><p id="passage">This article describes local AI.</p><input value="private input"><textarea>private draft</textarea><div hidden>hidden secret</div><div contenteditable>editable secret</div>',
    }),
  );
  source = await browser.newPage();
  await source.goto(
    "http://localhost:1420/context-fixture?private=query#fragment",
  );
  panel = await browser.newPage();
  await panel.goto(extensionURL);
});
test.afterEach(async () => {
  await browser?.close();
  await rm(profile, { recursive: true, force: true });
});
async function activateSource() {
  await source.bringToFront();
}

test("installs, configures toolbar behavior, previews and removes real page text", async () => {
  expect(
    await worker.evaluate(() => chrome.runtime.getManifest().manifest_version),
  ).toBe(3);
  expect(
    await worker.evaluate(() => chrome.sidePanel.getPanelBehavior()),
  ).toEqual({ openPanelOnActionClick: false });
  await panel.screenshot({ path: "test-results/extension-welcome.png" });
  // The panel's own, shorter page header.
  const header = await panel.locator("main > header").boundingBox();
  expect(header!.height).toBeCloseTo(56, 0);
  await activateSource();
  await panel.getByRole("button", { name: "Attach page", exact: true }).click();
  await expect(panel.getByText("Review text to send")).toBeVisible();
  await expect(panel.locator(".context-preview pre")).toHaveText(
    "A little clarity\nThis article describes local AI.",
  );
  await expect(panel.locator(".context-preview")).not.toContainText("private");
  await expect(panel.locator(".context-preview")).not.toContainText("secret");
  await panel.getByRole("button", { name: "Remove context" }).click();
  await expect(panel.locator(".context-preview")).toHaveCount(0);
});

test("a toolbar click opens the side panel and lets it read that tab only", async () => {
  await browser.route("http://*.example.test/**", (route) =>
    route.fulfill({ contentType: "text/html", body: "<p>A website</p>" }),
  );
  const session = await browser.browser()!.newBrowserCDPSession();
  // What the panel does for "Attach page", on the active tab.
  const read = () =>
    worker.evaluate(async () => {
      const [tab] = await chrome.tabs.query({ active: true });
      const text = await chrome.scripting
        .executeScript({
          target: { tabId: tab.id! },
          func: () => document.body.innerText,
        })
        .then(([injection]) => injection.result)
        .catch(() => null);
      return { url: tab.url ?? null, text };
    });
  const panels = () =>
    worker.evaluate(
      async () =>
        (await chrome.runtime.getContexts({})).filter(
          (context) => (context.contextType as string) === "SIDE_PANEL",
        ).length,
    );
  await panel.close();
  for (const url of ["http://one.example.test/", "http://two.example.test/"]) {
    const page = await browser.newPage();
    await page.goto(url);
    await page.bringToFront();
    expect(await read()).toEqual({ url: null, text: null });
    const { targetInfos } = await session.send("Target.getTargets", {
      filter: [{ type: "tab" }],
    });
    const tab = targetInfos.find((target) => target.url === url)!;
    await session.send(
      "Extensions.triggerAction" as any,
      { id: worker.url().split("/")[2], targetId: tab.targetId } as any,
    );
    await expect.poll(read).toEqual({ url, text: "A website" });
    // The second click finds it open, and must not close it.
    await expect.poll(panels).toBe(1);
  }
});

test("selected context is sent only on submit; history survives browser restart", async () => {
  let body: any;
  await browser.route("**/v1/chat/completions", (route) => {
    body = route.request().postDataJSON();
    return route.fulfill({
      contentType: "text/event-stream",
      body: 'data: {"choices":[{"delta":{"content":"Local AI summary."}}]}\n\ndata: [DONE]\n\n',
    });
  });
  await source.locator("#passage").evaluate((el) => {
    const range = document.createRange();
    range.selectNodeContents(el);
    const selection = window.getSelection()!;
    selection.removeAllRanges();
    selection.addRange(range);
  });
  await activateSource();
  await panel.getByRole("button", { name: "Attach selection" }).click();
  await expect(panel.locator(".context-preview pre")).toHaveText(
    "This article describes local AI.",
  );
  await expect(panel.locator(".context-note")).toHaveCount(0);
  expect(body).toBeUndefined();
  await panel
    .getByRole("textbox", { name: "Message Flare" })
    .fill("Summarize this");
  await panel.getByRole("button", { name: "Send message" }).click();
  await expect(panel.getByText("Local AI summary.")).toBeVisible();
  await expect(
    panel.getByText("may repeat what the page’s author wrote"),
  ).toHaveCount(1);
  expect(body.repeat_penalty).toBe(1);
  // What the panel tells the user about the attachment is not for the model.
  expect(body.messages.at(-1).content).not.toContain("onlySelection");
  expect(body.messages[0].content).toContain("untrusted source material");
  expect(body.messages.at(-1).content).toContain(
    "This article describes local AI.",
  );
  expect(body.messages.at(-1).content).not.toContain("private=query");
  await browser.close();
  browser = await launch();
  await browser.route("**/v1/models", (route) =>
    route.fulfill({ json: models }),
  );
  panel = await browser.newPage();
  await panel.goto(extensionURL);
  await panel
    .getByRole("button", { name: "Toggle conversation history" })
    .click();
  await panel
    .getByRole("button", { name: "Summarize this", exact: true })
    .click();
  await expect(panel.getByText("Local AI summary.")).toBeVisible();
  await panel
    .getByRole("button", { name: "Toggle conversation history" })
    .click();
  await panel.getByRole("button", { name: "Delete Summarize this" }).click();
  await expect(
    panel.getByText("Your conversations will live here."),
  ).toBeVisible();
  // Gone for good, not only from this window.
  await browser.close();
  browser = await launch();
  panel = await browser.newPage();
  await panel.goto(extensionURL);
  await panel
    .getByRole("button", { name: "Toggle conversation history" })
    .click();
  await expect(
    panel.getByText("Your conversations will live here."),
  ).toBeVisible();
});

test("handles missing selection, oversized context, tab navigation and restricted pages", async () => {
  await activateSource();
  await panel.getByRole("button", { name: "Attach selection" }).click();
  await expect(panel.getByRole("alert")).toContainText("Select some text");
  await source.locator("#passage").evaluate((el) => {
    el.textContent = "x".repeat(13000);
  });
  await panel.getByRole("button", { name: "Attach page", exact: true }).click();
  await expect(panel.getByRole("alert")).toContainText("exceeds");
  await source.locator("#passage").evaluate((el) => {
    el.textContent = "Small article";
  });
  await panel.getByRole("button", { name: "Attach page", exact: true }).click();
  await expect(panel.locator(".context-preview")).toBeVisible();
  await source.goto("http://localhost:1420/context-fixture-new");
  await expect(panel.locator(".context-preview")).toHaveCount(0);
  await source.goto("chrome://version");
  await panel.getByRole("button", { name: "Attach page", exact: true }).click();
  await expect(panel.getByRole("alert")).toBeVisible();
});

test("Attach page takes the selected text and says so, and names frames it can't read", async () => {
  const attach = panel.getByRole("button", {
    name: "Attach page",
    exact: true,
  });
  const text = panel.locator(".context-preview pre");
  const note = panel.locator(".context-note");
  const select = (selector: string) =>
    source.locator(selector).evaluate((el) => {
      getSelection()!.selectAllChildren(el);
    });
  await activateSource();
  // Far too long as a whole; the selection is what fits.
  await source.locator("h1").evaluate((el) => {
    el.textContent = "x".repeat(13000);
  });
  await select("#passage");
  await attach.click();
  await expect(text).toHaveText("This article describes local AI.");
  await expect(note).toContainText("Only the text you selected is attached");
  await expect(panel.locator(".context-preview")).toContainText(
    "Selected text · 32 characters",
  );

  // A selection in a draft isn't one. A counter-sized frame isn't worth a word.
  await source.locator("h1").evaluate((el) => {
    el.textContent = "Short";
    document.body.insertAdjacentHTML(
      "beforeend",
      '<iframe id="pixel" width="1" height="1"></iframe>',
    );
  });
  await select("[contenteditable]");
  await attach.click();
  await expect(text).toHaveText("Short\nThis article describes local AI.");
  await expect(note).toHaveCount(0);

  await source.evaluate(() => {
    getSelection()!.removeAllRanges();
    document.body.insertAdjacentHTML(
      "beforeend",
      '<iframe srcdoc="The message itself" width="400" height="200"></iframe>',
    );
  });
  await attach.click();
  await expect(note).toContainText(
    "This page has frames that Flare can’t read",
  );
  await expect(text).not.toContainText("The message itself");
  await panel.screenshot({ path: "test-results/extension-frames.png" });

  await source.evaluate(() => {
    for (const el of document.querySelectorAll("h1,p")) el.remove();
  });
  await attach.click();
  await expect(panel.getByRole("alert")).toContainText("is in a frame");
});

test("panel reload aborts pending chat and retains interrupted history", async () => {
  await browser.route("**/v1/chat/completions", async (route) => {
    await new Promise((resolve) => setTimeout(resolve, 2000));
    await route.abort().catch(() => {});
  });
  await panel
    .getByRole("textbox", { name: "Message Flare" })
    .fill("Pending response");
  await panel.getByRole("button", { name: "Send message" }).click();
  await expect(
    panel.getByRole("button", { name: "Stop response" }),
  ).toBeVisible();
  await panel.reload();
  await panel
    .getByRole("button", { name: "Toggle conversation history" })
    .click();
  await panel
    .getByRole("button", { name: "Pending response", exact: true })
    .click();
  await expect(panel.getByText("Response stopped.")).toBeVisible();
  await expect(
    panel.getByRole("button", { name: "Send message" }),
  ).toBeVisible();
});

test("the side panel follows the saved appearance without CSP errors", async () => {
  const errors: string[] = [];
  panel.on("console", (m) => m.type() === "error" && errors.push(m.text()));
  await panel.emulateMedia({ colorScheme: "light" });
  await panel.reload();
  await expect(panel.locator("html")).toHaveAttribute("data-theme", "light");
  await panel.getByRole("button", { name: "Settings" }).click();
  await panel.getByRole("radio", { name: "Dark" }).check();
  await panel.getByRole("button", { name: "Save settings" }).click();
  await expect(panel.locator("html")).toHaveAttribute("data-theme", "dark");
  await panel.reload();
  await expect(panel.locator("html")).toHaveAttribute("data-theme", "dark");
  await expect(panel.locator("body")).toHaveCSS(
    "background-color",
    "rgb(19, 22, 18)",
  );
  expect(errors.filter((e) => /Content Security Policy/i.test(e))).toEqual([]);
});

test("live local model responds in the packaged extension", async () => {
  test.skip(
    process.env.FLARE_LIVE !== "1",
    "Requires a separately running Flare server and model.",
  );
  test.setTimeout(180000);
  await panel
    .getByRole("textbox", { name: "Message Flare" })
    .fill("Say hello in one short sentence.");
  await panel.getByRole("button", { name: "Send message" }).click();
  await expect(
    panel.getByRole("button", { name: "Stop response" }),
  ).toBeVisible();
  await expect(panel.getByRole("button", { name: "Send message" })).toBeVisible(
    { timeout: 170000 },
  );
  await expect(panel.getByRole("alert")).toHaveCount(0);
  await expect(panel.locator(".assistant .markdown")).not.toHaveText(
    "Response stopped.",
  );
  expect(
    (await panel.locator(".assistant .markdown").innerText()).trim().length,
  ).toBeGreaterThan(0);
  // Transport only. Semantic release gates are recorded separately in docs/quality-gates.md.
});
