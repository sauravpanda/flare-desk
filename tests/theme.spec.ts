import { test, expect, type Page } from "@playwright/test";

const canvas = { light: "rgb(250, 251, 247)", dark: "rgb(19, 22, 18)" };
const themeColor = { light: "#fafbf7", dark: "#131612" };

test.beforeEach(async ({ page }) => {
  await page.route("http://127.0.0.1:8080/v1/models", (route) =>
    route.fulfill({ json: { data: [{ id: "flare-local" }] } }),
  );
});

async function expectTheme(page: Page, theme: "light" | "dark") {
  const root = page.locator("html");
  await expect(root).toHaveAttribute("data-theme", theme);
  await expect(root).toHaveCSS("color-scheme", theme);
  await expect(page.locator("body")).toHaveCSS(
    "background-color",
    canvas[theme],
  );
  await expect(page.locator('meta[name="theme-color"]')).toHaveAttribute(
    "content",
    themeColor[theme],
  );
}

// Records the theme when parsing ends: after the blocking theme-init.js, but
// before any module script (React) has run.
function recordFirstTheme() {
  document.addEventListener("readystatechange", () => {
    if (document.readyState === "interactive")
      (window as unknown as { firstTheme?: string }).firstTheme =
        document.documentElement.dataset.theme ?? "none";
  });
}

async function chooseAppearance(page: Page, label: string) {
  await page.getByRole("button", { name: "Settings v0.1" }).click();
  await page.getByRole("radio", { name: label }).check();
  await page.getByRole("button", { name: "Save settings" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
}

test("each appearance applies, persists across reloads and previews live", async ({
  page,
}) => {
  await page.emulateMedia({ colorScheme: "light" });
  await page.goto("/");
  await expectTheme(page, "light");

  await chooseAppearance(page, "Dark");
  await expectTheme(page, "dark");
  // Raised surfaces sit above the canvas, and text stays light.
  await expect(page.locator(".composer")).toHaveCSS(
    "background-color",
    "rgb(26, 30, 24)",
  );
  await expect(page.locator(".welcome h1")).toHaveCSS(
    "color",
    "rgb(238, 242, 230)",
  );
  await page.reload();
  await expectTheme(page, "dark");

  await chooseAppearance(page, "Light");
  await expectTheme(page, "light");
  await page.emulateMedia({ colorScheme: "dark" });
  await expectTheme(page, "light");
  await page.reload();
  await expectTheme(page, "light");

  // Choosing previews the theme; closing without saving reverts it.
  await page.getByRole("button", { name: "Settings v0.1" }).click();
  await expect(page.getByRole("radio", { name: "Light" })).toBeChecked();
  await page.getByRole("radio", { name: "Dark" }).check();
  await expectTheme(page, "dark");
  await page.getByRole("button", { name: "Close settings" }).click();
  await expectTheme(page, "light");

  await chooseAppearance(page, "System");
  await expectTheme(page, "dark");
});

test("System follows prefers-color-scheme live and before first paint", async ({
  page,
}) => {
  await page.emulateMedia({ colorScheme: "dark" });
  await page.addInitScript(recordFirstTheme);
  await page.goto("/");
  expect(
    await page.evaluate(
      () => (window as unknown as { firstTheme?: string }).firstTheme,
    ),
  ).toBe("dark");
  await expectTheme(page, "dark");
  await page.emulateMedia({ colorScheme: "light" });
  await expectTheme(page, "light");
  await page.emulateMedia({ colorScheme: "dark" });
  await expectTheme(page, "dark");
});

test("a saved Dark choice paints dark first even when the system is light", async ({
  page,
}) => {
  await page.emulateMedia({ colorScheme: "light" });
  await page.goto("/");
  await chooseAppearance(page, "Dark");
  await page.addInitScript(recordFirstTheme);
  await page.reload();
  expect(
    await page.evaluate(
      () => (window as unknown as { firstTheme?: string }).firstTheme,
    ),
  ).toBe("dark");
});

test("focus rings, error banners and the phone drawer use the dark palette", async ({
  page,
}) => {
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.route("**/v1/chat/completions", (route) =>
    route.fulfill({ status: 500, body: "boom" }),
  );
  await page.goto("/");
  await page.getByRole("textbox", { name: "Message Flare" }).fill("Hello");
  await page.getByRole("button", { name: "Send message" }).click();
  const banner = page.getByRole("alert");
  await expect(banner).toBeVisible();
  await expect(banner).toHaveCSS("background-color", "rgb(37, 31, 19)");
  await page
    .getByRole("button", { name: "Toggle conversation history" })
    .click();
  await expect(page.locator(".sidebar")).toHaveCSS(
    "background-color",
    "rgb(24, 28, 22)",
  );
  await page.keyboard.press("Escape");
  await page.keyboard.press("Tab");
  const focused = page.locator(":focus-visible").first();
  await expect(focused).toHaveCSS("outline-color", "rgb(188, 212, 154)");
});
