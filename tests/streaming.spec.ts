import { test, expect, type Page } from "@playwright/test";
import { createServer, type ServerResponse } from "node:http";
import type { AddressInfo } from "node:net";

const delta = (content: string) =>
  `data: ${JSON.stringify({ choices: [{ index: 0, delta: { content }, finish_reason: null }] })}\n\n`;
const end = `data: ${JSON.stringify({ choices: [{ index: 0, delta: {}, finish_reason: "stop" }] })}\n\ndata: [DONE]\n\n`;

/** A real local server: routed responses can only be fulfilled whole. */
async function streamingServer() {
  const replies: ServerResponse[] = [];
  const closed: number[] = [];
  const server = createServer((request, response) => {
    response.setHeader("Access-Control-Allow-Origin", "*");
    response.setHeader("Access-Control-Allow-Headers", "*");
    if (request.method !== "POST") {
      response.end(JSON.stringify({ data: [{ id: "flare-local" }] }));
      return;
    }
    const index = replies.push(response) - 1;
    response.on("close", () => {
      if (!response.writableEnded) closed.push(index);
    });
    request.resume();
    response.writeHead(200, { "Content-Type": "text/event-stream" });
    response.flushHeaders();
  });
  await new Promise<void>((ready) => server.listen(0, "127.0.0.1", ready));
  return {
    url: `http://127.0.0.1:${(server.address() as AddressInfo).port}`,
    replies,
    closed,
    stop: () => {
      server.closeAllConnections();
      server.close();
    },
  };
}
async function open(page: Page, endpoint: string) {
  await page.goto("/");
  await page.getByRole("button", { name: "Settings v0.1" }).click();
  await page.getByLabel(/server address|endpoint/i).fill(endpoint);
  await page.getByRole("button", { name: "Save settings" }).click();
}
async function send(page: Page, text: string) {
  await page.getByRole("textbox", { name: "Message Flare" }).fill(text);
  await page.getByRole("button", { name: "Send message" }).click();
}

test("a reply appears as the server generates it, and a stop frees the composer", async ({
  page,
}) => {
  const server = await streamingServer();
  try {
    await open(page, server.url);
    await send(page, "Tell me a story");
    await expect.poll(() => server.replies.length).toBe(1);
    const [first] = server.replies;
    first.write(delta("Once 🌱"));
    await expect(page.getByText("Once 🌱")).toBeVisible();
    await expect(
      page.getByRole("button", { name: "Stop response" }),
    ).toBeVisible();
    // The next event splits inside the emoji's bytes.
    const bytes = Buffer.from(delta(" upon 🌍"));
    const split = bytes.indexOf(Buffer.from("🌍")) + 2;
    first.write(bytes.subarray(0, split));
    await page.waitForTimeout(50);
    first.write(bytes.subarray(split));
    await expect(page.getByText("Once 🌱 upon 🌍")).toBeVisible();

    await page.getByRole("button", { name: "Stop response" }).click();
    await expect.poll(() => server.closed).toEqual([0]);
    // A closed request is not proof that the server stopped.
    await expect(page.getByText(/cancellation unconfirmed/)).toBeVisible();
    await expect(page.getByText("Once 🌱 upon 🌍")).toBeVisible();

    await send(page, "Another");
    await expect.poll(() => server.replies.length).toBe(2);
    server.replies[1].end(delta("Second reply") + end);
    await expect(page.getByText("Second reply")).toBeVisible();
    await expect(
      page.getByRole("button", { name: "Send message" }),
    ).toBeVisible();
  } finally {
    server.stop();
  }
});

test("a reply cut off by the length limit says so, and a finished one doesn't", async ({
  page,
}) => {
  const server = await streamingServer();
  const note = page.getByText("this reply reached its length limit");
  const status = page.locator(".task-status");
  try {
    await open(page, server.url);
    await send(page, "Tell me a story");
    await expect.poll(() => server.replies.length).toBe(1);
    server.replies[0].end(
      delta("He looked at the sea, and") + end.replace("stop", "length"),
    );
    await expect(note).toBeVisible();
    await expect(status).toContainText("stopped at the length limit");
    await expect(status).not.toContainText("completed");

    await send(page, "Continue");
    await expect.poll(() => server.replies.length).toBe(2);
    server.replies[1].end(delta("smiled.") + end);
    await expect(status).toContainText("completed");
    // The first reply still says it; the second doesn't.
    await expect(note).toHaveCount(1);
  } finally {
    server.stop();
  }
});
