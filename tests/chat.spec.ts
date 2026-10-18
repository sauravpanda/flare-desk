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
