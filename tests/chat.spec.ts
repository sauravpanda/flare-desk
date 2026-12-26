import { test, expect } from "@playwright/test";
test.beforeEach(async ({ page }) => {
  await page.route("http://127.0.0.1:8080/v1/models", (route) =>
    route.fulfill({ json: { data: [{ id: "flare-local" }] } }),
  );
});
test("chat, persistence, search, new conversation, deletion, and settings", async ({
  page,
}) => {
  await page.route("**/v1/chat/completions", async (route) => {
    expect(route.request().postDataJSON().messages.at(-1).content).toBe(
      "Hello Flare",
    );
    await route.fulfill({
      contentType: "text/event-stream",
      body: 'data: {"choices":[{"delta":{"content":"Hello! Your local assistant is ready."}}]}\n\ndata: [DONE]\n\n',
    });
  });
  await page.goto("/");
  await expect(
    page.getByRole("heading", { name: "What’s on your mind?" }),
  ).toBeVisible();
  await page
    .getByRole("textbox", { name: "Message Flare" })
    .fill("Hello Flare");
  await page.getByRole("button", { name: "Send message" }).click();
  await expect(
    page.getByText("Hello! Your local assistant is ready."),
  ).toBeVisible();
  await page.reload();
  await page.getByRole("button", { name: "Hello Flare", exact: true }).click();
  await expect(
    page.getByText("Hello! Your local assistant is ready."),
  ).toBeVisible();
  await page
    .getByRole("textbox", { name: "Search conversations" })
    .fill("missing");
  await expect(page.getByText("No conversations found.")).toBeVisible();
  await page.getByRole("textbox", { name: "Search conversations" }).fill("");
  await page.getByRole("button", { name: "New conversation" }).click();
  await expect(
    page.getByRole("heading", { name: "What’s on your mind?" }),
  ).toBeVisible();
  await page.getByRole("button", { name: "Settings v0.1" }).click();
  await page.getByRole("button", { name: "Test connection" }).click();
  await expect(page.getByRole("status")).toContainText("Connected.");
  await page.getByLabel("Instructions for Flare").fill("Keep answers short.");
  await page.getByRole("button", { name: "Save settings" }).click();
  await page.getByRole("button", { name: "Delete Hello Flare" }).click();
  await expect(
    page.getByText("Your conversations will live here."),
  ).toBeVisible();
});
test("connection error and retry preserve the user message", async ({
  page,
}) => {
  let attempts = 0;
  await page.route("**/v1/chat/completions", (route) => {
    if (++attempts === 1)
      return route.fulfill({
        status: 503,
        json: { error: { message: "No model loaded" } },
      });
    const users = route
      .request()
      .postDataJSON()
      .messages.filter((m: { role: string }) => m.role === "user");
    expect(users).toHaveLength(1);
    return route.fulfill({
      contentType: "text/event-stream",
      body: 'data: {"choices":[{"delta":{"content":"Now connected."}}]}\n\ndata: [DONE]\n\n',
    });
  });
  await page.goto("/");
  await page.getByRole("textbox", { name: "Message Flare" }).fill("Hi");
  await page.getByRole("button", { name: "Send message" }).click();
  await expect(page.getByRole("alert")).toContainText("No model loaded");
  await page.getByRole("button", { name: "Retry" }).click();
  await expect(page.getByText("Now connected.")).toBeVisible();
});
test("stopping a pending response restores the composer", async ({ page }) => {
  await page.route("**/v1/chat/completions", async (route) => {
    await new Promise((resolve) => setTimeout(resolve, 1500));
    await route.abort().catch(() => {});
  });
  await page.goto("/");
  await page.getByRole("textbox", { name: "Message Flare" }).fill("Hi");
  await page.getByRole("button", { name: "Send message" }).click();
  await page.getByRole("button", { name: "Stop response" }).click();
  await expect(
    page.getByRole("button", { name: "Send message" }),
  ).toBeVisible();
  await expect(page.getByText("Response stopped.")).toBeVisible();
});

test("legacy migration preserves interrupted attachments and keeps an exact rollback copy", async ({
  page,
}) => {
  const legacy = {
    settings: {
      endpoint: "http://127.0.0.1:8080",
      model: "flare-local",
      systemPrompt: "Helpful",
    },
    conversations: [
      {
        id: "legacy",
        title: "Saved note",
        updatedAt: 1,
        messages: [
          {
            id: "u",
            role: "user",
            content: "Saved question",
            context: {
              kind: "page",
              title: "Note",
              url: "https://example.org",
              text: "Saved context",
            },
          },
          {
            id: "a",
            role: "assistant",
            content: "Partial answer",
            interrupted: true,
          },
        ],
      },
    ],
  };
  await page.addInitScript((value) => {
    if (!localStorage.getItem("flare-desk:v1"))
      localStorage.setItem("flare-desk:v1", JSON.stringify(value));
  }, legacy);
  await page.goto("/");
  await page.getByRole("button", { name: "Saved note", exact: true }).click();
  await expect(page.getByText("Partial answer")).toBeVisible();
  await expect(page.getByText("Response interrupted")).toBeVisible();
  const stored = await page.evaluate(() =>
    JSON.parse(localStorage.getItem("flare-desk:host:v1")!),
  );
  expect(stored.conversations).toEqual(legacy.conversations);
  expect(JSON.parse(stored.legacyBackup)).toEqual(legacy);
  await page.reload();
  await expect(
    page.getByRole("button", { name: "Saved note", exact: true }),
  ).toHaveCount(1);
});

test("migration failure is visible and blocks sending without replacing source data", async ({
  page,
}) => {
  await page.addInitScript(() =>
    localStorage.setItem("flare-desk:v1", "{broken"),
  );
  await page.goto("/");
  await expect(page.getByRole("alert")).toBeVisible();
  await page
    .getByRole("textbox", { name: "Message Flare" })
    .fill("Do not lose history");
  await expect(
    page.getByRole("button", { name: "Send message" }),
  ).toBeDisabled();
  expect(await page.evaluate(() => localStorage.getItem("flare-desk:v1"))).toBe(
    "{broken",
  );
  expect(
    await page.evaluate(() => localStorage.getItem("flare-desk:host:v1")),
  ).toBeNull();
});

test("native bridge reattaches after webview reload without cancelling host work", async ({
  page,
}) => {
  // Simulate the native command boundary, kept outside the page's lifetime.
  let snapshot: any = {
    version: 1,
    deviceId: "native-device",
    conversations: [],
    tasks: [],
    settings: {
      endpoint: "http://127.0.0.1:8080",
      model: "flare-local",
      systemPrompt: "Helpful",
    },
  };
  let cancellations = 0;
  await page.exposeFunction("nativeCommand", (command: string, args: any) => {
    if (command === "desk_initialize" || command === "desk_snapshot")
      return snapshot;
    if (command === "desk_cancel") {
      cancellations++;
      return;
    }
    if (command === "desk_submit") {
      const task = {
        id: "native-task",
        ownerDevice: "native-device",
        conversationId: args.input.conversation.id,
        state: "running",
        attempt: 1,
        error: null,
        cancellation: "none",
      };
      snapshot = {
        ...snapshot,
        tasks: [task],
        conversations: [
          {
            ...args.input.conversation,
            messages: [
              ...args.input.conversation.messages,
              {
                id: "answer",
                role: "assistant",
                content: "",
                interrupted: true,
              },
            ],
          },
        ],
      };
      return task;
    }
    throw new Error(`Unexpected command: ${command}`);
  });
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
  await page
    .getByRole("textbox", { name: "Message Flare" })
    .fill("Native work");
  await page.getByRole("button", { name: "Send message" }).click();
  await expect(page.getByLabel("Task progress")).toContainText("running");
  await page.reload();
  expect(cancellations).toBe(0);
  // Host completes while the new webview observes snapshots.
  snapshot.tasks[0].state = "completed";
  snapshot.conversations[0].messages[1] = {
    id: "answer",
    role: "assistant",
    content: "Completed independently",
    interrupted: false,
  };
  await page.getByRole("button", { name: "Native work", exact: true }).click();
  await expect(page.getByText("Completed independently")).toBeVisible();
  await expect(page.getByLabel("Task progress")).toContainText("completed");
});

test("a second panel cannot recover the first panel's live task", async ({
  page,
  context,
}) => {
  await page.goto("/");
  await expect(
    page.getByRole("button", { name: "Settings v0.1" }),
  ).toBeEnabled();
  const second = await context.newPage();
  await second.goto("/");
  await expect(second.getByRole("alert")).toContainText(
    "Another Flare Desk panel owns this storage",
  );
  await expect(
    page.getByRole("button", { name: "Settings v0.1" }),
  ).toBeEnabled();
  await second.close();
});

test("the page header keeps its size at each width", async ({ page }) => {
  await page.goto("/");
  const header = page.locator("main > header");
  for (const [width, height] of [
    [1200, 78],
    [720, 64],
    [390, 56],
  ]) {
    await page.setViewportSize({ width, height: 820 });
    await page.reload();
    await expect
      .poll(async () => (await header.boundingBox())!.height)
      .toBeCloseTo(height, 0);
  }
});

// 720 is the smallest window the desktop app allows (tauri.conf.json).
for (const width of [600, 601, 719, 720, 721])
  for (const input of ["mouse", "keyboard"] as const)
    test(`a saved conversation opens at ${width} wide by ${input}`, async ({
      page,
    }) => {
      await page.route("**/v1/chat/completions", (route) =>
        route.fulfill({
          contentType: "text/event-stream",
          body: 'data: {"choices":[{"delta":{"content":"A saved reply."}}]}\n\ndata: [DONE]\n\n',
        }),
      );
      await page.setViewportSize({ width, height: 820 });
      await page.goto("/");
      const message = page.getByRole("textbox", { name: "Message Flare" });
      await message.fill("Saved question");
      await message.press("Enter");
      const reply = page.getByText("A saved reply.");
      await expect(reply).toBeVisible();
      await page.reload();
      await expect(message).toBeVisible();
      await expect(reply).toBeHidden();

      const use = async (name: string) => {
        const button = page.getByRole("button", { name, exact: true });
        if (input === "mouse") return button.click();
        for (let presses = 0; presses < 20; presses++) {
          await page.keyboard.press("Tab");
          if (await button.evaluate((b) => b === document.activeElement))
            return page.keyboard.press("Enter");
        }
        throw new Error(`Tab never reached ${name}`);
      };
      if (width <= 600) await use("Toggle conversation history");
      await use("Saved question");
      await expect(reply).toBeVisible();
    });

test.describe("phone layout", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

  test("conversation drawer opens, traps the page, and closes", async ({
    page,
  }) => {
    await page.route("**/v1/chat/completions", (route) =>
      route.fulfill({
        contentType: "text/event-stream",
        body: 'data: {"choices":[{"delta":{"content":"Hi from your phone."}}]}\n\ndata: [DONE]\n\n',
      }),
    );
    await page.goto("/");
    const toggle = page.getByRole("button", {
      name: "Toggle conversation history",
    });
    const drawer = page.getByRole("dialog", { name: "Conversations" });
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
    // Closed drawer is off-screen and out of the accessibility tree.
    await expect(drawer).toBeHidden();
    await page.getByRole("textbox", { name: "Message Flare" }).fill("Hello");
    await page.getByRole("button", { name: "Send message" }).click();
    await expect(page.getByText("Hi from your phone.")).toBeVisible();

    await toggle.click();
    await expect(drawer).toBeVisible();
    await expect(drawer).toBeInViewport({ ratio: 1 });
    await expect(toggle).toHaveAttribute("aria-expanded", "true");
    // The page behind the drawer is inert while it is open.
    await expect(page.locator("main")).toHaveAttribute("inert");
    await page.keyboard.press("Escape");
    await expect(drawer).toBeHidden();
    await expect(page.locator("main")).not.toHaveAttribute("inert");
    await expect(toggle).toBeFocused();

    await toggle.click();
    await drawer.getByRole("button", { name: "New conversation" }).click();
    await expect(drawer).toBeHidden();
    await expect(
      page.getByRole("heading", { name: "What’s on your mind?" }),
    ).toBeVisible();

    await toggle.click();
    await drawer.getByRole("button", { name: "Hello", exact: true }).click();
    await expect(drawer).toBeHidden();
    await expect(page.getByText("Hi from your phone.")).toBeVisible();

    await toggle.click();
    await drawer.getByRole("button", { name: "Close conversations" }).click();
    await expect(drawer).toBeHidden();

    await toggle.click();
    await drawer.getByRole("button", { name: "Settings" }).click();
    await expect(drawer).toBeHidden();
    const settings = page.getByRole("dialog").filter({
      has: page.getByRole("heading", { name: "A home for your AI." }),
    });
    await expect(settings).toBeInViewport({ ratio: 1 });
    await settings.getByRole("button", { name: "Close settings" }).click();
  });

  test("composer fits the phone and touch targets are at least 44px", async ({
    page,
  }) => {
    await page.goto("/");
    const composer = page.locator(".composer");
    await expect(composer).toBeInViewport({ ratio: 1 });
    const box = (await composer.boundingBox())!;
    expect(box.x).toBeGreaterThanOrEqual(0);
    expect(box.x + box.width).toBeLessThanOrEqual(390);
    // Text inputs at 16px keep iOS from zooming the page on focus.
    const textbox = page.getByRole("textbox", { name: "Message Flare" });
    expect(await textbox.evaluate((el) => getComputedStyle(el).fontSize)).toBe(
      "16px",
    );
    // No horizontal scrolling at phone width.
    expect(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= window.innerWidth,
      ),
    ).toBe(true);

    for (const name of [
      "Toggle conversation history",
      "New conversation",
      "Settings",
      "Send message",
    ]) {
      const target = (await page
        .getByRole("button", { name, exact: true })
        .boundingBox())!;
      expect(target.width, name).toBeGreaterThanOrEqual(44);
      expect(target.height, name).toBeGreaterThanOrEqual(44);
    }

    // Simulated on-screen keyboard: the shell shrinks so the composer stays
    // above it (useKeyboardInset publishes the covered height).
    await page.evaluate(() =>
      document.documentElement.style.setProperty("--keyboard-inset", "300px"),
    );
    await expect(composer).toBeInViewport({ ratio: 1 });
    const raised = (await composer.boundingBox())!;
    expect(raised.y + raised.height).toBeLessThanOrEqual(844 - 300);
    await expect(
      page.getByRole("button", { name: "Toggle conversation history" }),
    ).toBeInViewport();
  });
});

test("desktop width keeps the persistent sidebar", async ({ page }) => {
  await page.goto("/");
  await expect(
    page.getByRole("button", { name: "Toggle conversation history" }),
  ).toHaveCount(0);
  await expect(
    page.getByRole("navigation", { name: "Conversations" }),
  ).toBeVisible();
  await expect(page.getByRole("dialog")).toHaveCount(0);
});

for (const width of [720, 1000, 1200])
  test(`Send is at the right edge at ${width} wide`, async ({ page }) => {
    await page.setViewportSize({ width, height: 700 });
    await page.goto("/");
    const right = (selector: string) =>
      page.locator(selector).evaluate((el) => el.getBoundingClientRect().right);
    await expect(page.locator(".send")).toBeVisible();
    expect(
      Math.abs((await right(".composer-toolbar")) - (await right(".send"))),
    ).toBeLessThan(1);
  });
