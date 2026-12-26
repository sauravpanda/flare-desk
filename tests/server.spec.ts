import { test, expect, type Page } from "@playwright/test";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";

// Real servers, not mocked routes: what a browser does with a redirect is
// the point of the last test.
const running: Server[] = [];
async function serve(
  answer: (path: string) => {
    status?: number;
    headers?: Record<string, string>;
    body?: string;
  },
  cors: Record<string, string> = {
    "Access-Control-Allow-Origin": "*",
    "Access-Control-Allow-Headers": "*",
  },
) {
  const server = createServer((request, response) => {
    const { status = 200, headers = {}, body = "" } = answer(request.url!);
    response.writeHead(status, { ...cors, ...headers });
    response.end(body);
  });
  running.push(server);
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  return `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
}
test.afterEach(() => {
  for (const server of running.splice(0)) server.close();
});
const json = { "Content-Type": "application/json" };

async function connect(page: Page, address: string) {
  await page.route("http://127.0.0.1:8080/**", (route) => route.abort());
  await page.goto("/");
  await page.getByRole("button", { name: "Settings v0.1" }).click();
  await page.getByLabel("Server address").fill(address);
  await page.getByRole("button", { name: "Test connection" }).click();
  return expect(page.getByRole("dialog").getByRole("status"));
}

test("a server that isn't running is explained", async ({ page }) => {
  const address = await serve(() => ({}));
  await new Promise((done) => running.pop()!.close(done));
  await (
    await connect(page, address)
  ).toHaveText(
    "Could not reach Flare. Start your local server, and check that no other program is using this address.",
  );
});

test("something else on the port is not taken for Flare", async ({ page }) => {
  const website = () => ({
    headers: { "Content-Type": "text/html" },
    body: "<html>Another program</html>",
  });
  const status = await connect(page, await serve(website));
  await status.toContainText(
    "Something other than a Flare server answered at this address.",
  );
  // Most programs don't let other pages read their answers.
  await page.getByLabel("Server address").fill(await serve(website, {}));
  await page.getByRole("button", { name: "Test connection" }).click();
  await status.toContainText("check that no other program is using");
});

test("a server without a model says how to start it with one", async ({
  page,
}) => {
  // What flare-server answers when started without --model.
  const address = await serve((path) => ({
    headers: json,
    body: JSON.stringify(
      path === "/health"
        ? { status: "ok", model: null }
        : { object: "list", data: [{ id: "flare-local" }] },
    ),
  }));
  await (
    await connect(page, address)
  ).toContainText(
    "The Flare server has no model loaded. Start it again with --model",
  );
});

test("the status line and Test connection agree", async ({ page }) => {
  let model: string | null = null;
  const address = await serve((path) => ({
    headers: json,
    body: JSON.stringify(
      path === "/health"
        ? { status: "ok", model }
        : { object: "list", data: [{ id: "flare-local" }] },
    ),
  }));
  const line = page.locator("footer");
  const status = await connect(page, address);
  await status.toContainText("no model loaded");
  await page.getByRole("button", { name: "Save settings" }).click();
  await expect(line).toContainText("Local server has no model loaded");
  // Restarted with a model, then without one again.
  for (model of ["flare-local", null]) {
    await page.getByRole("button", { name: "Settings v0.1" }).click();
    await page.getByRole("button", { name: "Test connection" }).click();
    await status.toContainText(model ? "Connected." : "no model loaded");
    await expect(line).toContainText(
      model ? "Local server connected" : "Local server has no model loaded",
    );
    await page.keyboard.press("Escape");
  }
  // It also finds out by itself.
  model = "flare-local";
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(line).toContainText("Local server connected");
});

test("a server that goes away is noticed by the message that fails", async ({
  page,
}) => {
  const address = await serve((path) => ({
    headers: json,
    body: path.endsWith("/models")
      ? '{"data":[{"id":"flare-local"}]}'
      : '{"status":"ok","model":"flare-local"}',
  }));
  await (await connect(page, address)).toContainText("Connected");
  await page.getByRole("button", { name: "Save settings" }).click();
  await expect(page.getByText("Local server connected")).toBeVisible();
  const server = running.pop()!;
  server.closeAllConnections();
  await new Promise((done) => server.close(done));
  await page.getByRole("textbox", { name: "Message Flare" }).fill("Hello");
  await page.getByRole("button", { name: "Send message" }).click();
  await expect(page.getByRole("alert")).toContainText("Could not reach Flare.");
  await expect(page.getByText("Local server offline")).toBeVisible();
});

test("a server on another computer is refused, and so is a redirect", async ({
  page,
}) => {
  const status = await connect(page, "http://192.168.1.20:8080");
  await status.toHaveText(
    "Use a local HTTP address, such as http://127.0.0.1:8080.",
  );
  let reached = 0;
  const elsewhere = await serve(() => {
    reached++;
    return { headers: json, body: '{"data":[{"id":"elsewhere"}]}' };
  });
  const address = await serve((path) => ({
    status: 307,
    headers: { Location: elsewhere + path },
  }));
  await page.getByLabel("Server address").fill(address);
  await page.getByRole("button", { name: "Test connection" }).click();
  await status.toContainText("points somewhere else");
  expect(reached).toBe(0);
});
