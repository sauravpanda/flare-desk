import { defineConfig } from "@playwright/test";
// Set FLARE_TEST_PORT when another checkout's dev server holds the default
// port; Playwright would otherwise reuse that server and test its code.
const port = Number(process.env.FLARE_TEST_PORT) || 1420;
const url = `http://127.0.0.1:${port}`;
export default defineConfig({
  testDir: "./tests",
  use: {
    baseURL: url,
    viewport: { width: 1280, height: 850 },
  },
  webServer: {
    command: `npm run dev -- --port ${port}`,
    url,
    reuseExistingServer: !process.env.CI,
  },
});
