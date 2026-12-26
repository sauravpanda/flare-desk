import { test, expect, type Page } from "@playwright/test";

type MockOptions = {
  freeBytes?: number;
  runtime?: "native" | "http";
  modelPath?: string;
  endpoint?: string;
  conversations?: unknown[];
  tasks?: unknown[];
  /** List a third model, as the real catalog does. */
  compact?: boolean;
  /** Bytes of the third model that an earlier run of the app downloaded. */
  partial?: number;
};
const server = "http://127.0.0.1:8080/v1/models";

/**
 * Stands in for the app's Rust host: the desk commands, the model catalog and
 * a download that streams progress events. Nothing touches the network.
 */
async function mockApp(page: Page, options: MockOptions = {}) {
  await page.addInitScript((opts: MockOptions) => {
    const MB = 1_000_000;
    const total = 651 * MB;
    const callbacks = new Map<number, (event: unknown) => void>();
    let nextCallback = 1;
    const state: any = {
      submitted: [] as string[],
      snapshot: {
        version: 1,
        deviceId: "phone",
        conversations: opts.conversations ?? [],
        tasks: opts.tasks ?? [],
        settings: {
          endpoint: opts.endpoint ?? "http://127.0.0.1:8080",
          model: "flare-local",
          systemPrompt: "Helpful",
          runtime: opts.runtime ?? "native",
          modelPath: opts.modelPath ?? null,
          tokenizerPath: null,
        },
      },
      entry: {
        id: "qwen3-0.6b-q8_0",
        name: "Qwen3 0.6B",
        label: "Fast",
        summary: "Quick everyday chat that fits comfortably on a phone.",
        tradeoff: "Fastest replies. Can lose track on harder questions.",
        goodFor: ["Short answers", "Rewording", "Brainstorming"],
        recommended: true,
        engine: {
          architecture: "qwen3",
          parameters: 6e8,
          quantization: "Q8_0",
        },
        model: {
          file: "m.gguf",
          url: "https://huggingface.co/x",
          bytes: total - 11 * MB,
          sha256: "0".repeat(64),
        },
        tokenizer: {
          file: "tokenizer.json",
          url: "https://huggingface.co/y",
          bytes: 11 * MB,
          sha256: "1".repeat(64),
        },
        installed: null,
        download: null,
      },
      // Listed but never downloaded in these tests.
      better: {
        id: "qwen3-1.7b-q4_k_m",
        name: "Qwen3 1.7B",
        label: "Better",
        summary: "Clearer, more accurate answers.",
        tradeoff:
          "Smarter, but replies come about half as fast and the download is larger.",
        goodFor: ["Explanations"],
        recommended: false,
        engine: {
          architecture: "qwen3",
          parameters: 1.7e9,
          quantization: "Q4_K_M",
        },
        model: {
          file: "b.gguf",
          url: "https://huggingface.co/b",
          bytes: 1_107 * MB,
          sha256: "2".repeat(64),
        },
        tokenizer: {
          file: "tokenizer.json",
          url: "https://huggingface.co/y",
          bytes: 11 * MB,
          sha256: "1".repeat(64),
        },
        installed: null,
        download: null,
      },
      timer: 0,
    };
    (window as any).mockState = state;
    const emit = (progress: any) => {
      state.entry.download = progress;
      for (const cb of callbacks.values())
        cb({ event: "model-download", id: 0, payload: progress });
    };
    const progress = (s: string, received: number) => ({
      id: state.entry.id,
      state: s,
      received,
      total,
      bytesPerSec: 40 * MB,
      message: null,
    });
    const commands: Record<string, (args: any) => unknown> = {
      desk_initialize: () => state.snapshot,
      desk_snapshot: () => state.snapshot,
      desk_settings: ({ settings }) => {
        state.snapshot = { ...state.snapshot, settings };
      },
      desk_models: () => ({
        models: [
          state.entry,
          state.better,
          ...(opts.compact
            ? [
                {
                  ...state.better,
                  id: "compact",
                  name: "Qwen3 Compact",
                  label: "Compact",
                  download: opts.partial
                    ? {
                        id: "compact",
                        state: "paused",
                        received: opts.partial,
                        total: 1_118 * MB,
                        bytesPerSec: 0,
                        message: null,
                      }
                    : null,
                },
              ]
            : []),
        ],
        freeBytes: opts.freeBytes ?? 48e9,
      }),
      desk_download_model: () => {
        let received = state.entry.download?.received ?? 0;
        emit(progress("downloading", received));
        clearInterval(state.timer);
        state.timer = setInterval(() => {
          received = Math.min(total, received + 40 * MB);
          if (received < total) return emit(progress("downloading", received));
          clearInterval(state.timer);
          emit(progress("verifying", total));
          setTimeout(() => {
            state.entry.installed = {
              model: "/data/models/qwen3/m.gguf",
              tokenizer: "/data/models/qwen3/tokenizer.json",
            };
            state.entry.download = null;
            emit(progress("installed", total));
          }, 100);
        }, 60);
      },
      desk_pause_download: () => {
        clearInterval(state.timer);
        emit(progress("paused", state.entry.download.received));
      },
      desk_cancel_download: () => {
        clearInterval(state.timer);
        emit(progress("cancelled", 0));
      },
      desk_check_model: () => ({
        name: "m",
        bytes: total,
        contextTokens: 2048,
        threads: 4,
      }),
      desk_submit: ({ input }) => {
        const text = input.conversation.messages.at(-1).content;
        state.submitted.push(text);
        const task = {
          id: "task-1",
          ownerDevice: "phone",
          conversationId: input.conversation.id,
          state: "completed",
          attempt: 1,
          error: null,
          cancellation: "none",
          settings: input.settings,
        };
        state.snapshot = {
          ...state.snapshot,
          tasks: [task],
          conversations: [
            {
              ...input.conversation,
              messages: [
                ...input.conversation.messages,
                {
                  id: "a",
                  role: "assistant",
                  content: "Hello! I run on your phone.",
                },
              ],
            },
          ],
        };
        return task;
      },
      "plugin:event|listen": () => 1,
      "plugin:event|unlisten": () => undefined,
    };
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: {
        transformCallback: (cb: (event: unknown) => void) => {
          const id = nextCallback++;
          callbacks.set(id, cb);
          return id;
        },
        invoke: async (command: string, args: any) => {
          const handler = commands[command];
          if (!handler) throw new Error(`Unexpected command: ${command}`);
          return handler(args ?? {});
        },
      },
      __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => undefined },
    });
  }, options);
}

test.describe("first-run onboarding on a phone", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

  test("setup fits iOS's largest text", async ({ page }) => {
    await page.setViewportSize({ width: 375, height: 667 });
    await mockApp(page);
    await page.goto("/");
    await page.addStyleTag({ content: ":root { font-size: 53px; }" });
    const body = page.locator(".onboarding-body");
    const fits = async () => {
      await expect(page.locator(".onboarding-intro")).toHaveCSS(
        "font-size",
        "52px",
      );
      expect(
        await page
          .locator(".onboarding *:not(.spark)")
          .evaluateAll(
            (all) =>
              all.filter((e) => e.getBoundingClientRect().right > innerWidth)
                .length,
          ),
      ).toBe(0);
      // Room to read above the buttons.
      expect((await body.boundingBox())!.height).toBeGreaterThan(300);
    };
    await fits();
    await page.getByRole("button", { name: "Get started" }).click();
    await fits();
    await page.getByRole("button", { name: /^Download/ }).click();
    await expect(page.getByRole("button", { name: "Pause" })).toBeInViewport();
    await fits();
  });

  test("welcome, choose, download with pause and resume, then say hi", async ({
    page,
  }) => {
    await mockApp(page);
    await page.goto("/");
    const dialog = page.getByRole("dialog", {
      name: "Your own AI, on this phone.",
    });
    await expect(dialog).toBeVisible();
    await expect(
      page.getByText("Conversations never leave this device."),
    ).toBeVisible();
    await page.getByRole("button", { name: "Get started" }).click();

    await expect(
      page.getByRole("heading", { name: "Pick a model" }),
    ).toBeVisible();
    const card = page.getByRole("radio", { name: /Qwen3 0\.6B/ });
    await expect(card).toBeChecked();
    await expect(page.getByText("Recommended")).toBeVisible();
    await expect(card).toHaveAccessibleName(/Fast/);
    await expect(page.getByText(/Fastest replies/)).toBeVisible();
    await expect(
      page.getByText("Needs 651 MB of the 48.0 GB free on this device."),
    ).toBeVisible();
    await expect(page.getByText(/Use Wi-Fi if your data plan/)).toBeVisible();

    // The bigger model says what it costs before anything downloads.
    const better = page.getByRole("radio", { name: /Qwen3 1\.7B/ });
    await expect(better).toHaveAccessibleName(/Better/);
    await page.getByText("Qwen3 1.7B").click();
    await expect(better).toBeChecked();
    await expect(page.getByText(/about half as fast/)).toBeVisible();
    await expect(
      page.getByText(/1\.1 GB is a big download\. Use Wi-Fi/),
    ).toBeVisible();
    await expect(
      page.getByRole("button", { name: "Download 1.1 GB" }),
    ).toBeEnabled();
    await page.getByText("Qwen3 0.6B").click();
    await expect(card).toBeChecked();
    await page.getByRole("button", { name: "Download 651 MB" }).click();

    const bar = page.getByRole("progressbar", {
      name: "Downloading Qwen3 0.6B",
    });
    await expect(bar).toBeVisible();
    await expect(page.getByText(/MB of 651 MB/)).toBeVisible();
    await page.getByRole("button", { name: "Pause" }).click();
    await expect(
      page.getByRole("heading", { name: "Download paused" }),
    ).toBeVisible();
    const paused = Number(await bar.getAttribute("aria-valuenow"));
    expect(paused).toBeGreaterThan(0);
    expect(paused).toBeLessThan(100);
    await page.getByRole("button", { name: "Resume" }).click();

    await expect(
      page.getByRole("heading", { name: "Flare is ready." }),
    ).toBeVisible({ timeout: 10_000 });
    const saved = await page.evaluate(
      () => (window as any).mockState.snapshot.settings,
    );
    expect(saved).toMatchObject({
      runtime: "native",
      model: "Qwen3 0.6B",
      modelPath: "/data/models/qwen3/m.gguf",
      tokenizerPath: "/data/models/qwen3/tokenizer.json",
    });

    // Every control on the last screen is comfortably tappable.
    for (const name of ["Say hi", "Start with an empty chat"]) {
      const box = (await page.getByRole("button", { name }).boundingBox())!;
      expect(box.height).toBeGreaterThanOrEqual(44);
      expect(box.x + box.width).toBeLessThanOrEqual(390);
    }
    await page.getByRole("button", { name: "Say hi" }).click();
    await expect(dialog).toHaveCount(0);
    await expect(page.getByText("Hello! I run on your phone.")).toBeVisible();
    expect(
      await page.evaluate(() => (window as any).mockState.submitted),
    ).toEqual(["Hi Flare! What can you help me with?"]);
    await expect(page.getByText("Model runs on this device")).toBeVisible();
  });

  test("cancel returns to the model list; skip opens Settings and is remembered", async ({
    page,
  }) => {
    await mockApp(page);
    await page.goto("/");
    await page.getByRole("button", { name: "Get started" }).click();
    await page.getByRole("button", { name: "Download 651 MB" }).click();
    await expect(page.getByRole("progressbar")).toBeVisible();
    await page.getByRole("button", { name: "Cancel download" }).click();
    await expect(
      page.getByRole("heading", { name: "Pick a model" }),
    ).toBeVisible();

    for (const name of ["Back", "Skip to Settings"]) {
      const box = (await page.getByRole("button", { name }).boundingBox())!;
      expect(box.height).toBeGreaterThanOrEqual(44);
    }
    await page.getByRole("button", { name: "Skip to Settings" }).click();
    await expect(
      page.getByRole("heading", { name: "A home for your AI." }),
    ).toBeVisible();
    // The same models are managed in Settings; picking a file is the advanced path.
    await expect(page.getByRole("heading", { name: "Models" })).toBeVisible();
    await expect(
      page.getByRole("button", { name: "Download", exact: true }),
    ).toHaveCount(2);
    await expect(page.locator(".model-row .model-label")).toHaveText([
      "Fast",
      "Better",
    ]);
    // Only the large download carries the Wi-Fi note in the list.
    await expect(page.locator(".model-row .model-caution")).toHaveCount(1);
    await expect(page.locator(".model-row .model-caution")).toContainText(
      "1.1 GB is a big download",
    );
    await expect(page.getByText("Use your own model file")).toBeVisible();

    await page.reload();
    await expect(
      page.getByRole("heading", { name: "What’s on your mind?" }),
    ).toBeVisible();
    await expect(page.getByRole("dialog")).toHaveCount(0);
  });

  test("blocks the download when the device is short on storage", async ({
    page,
  }) => {
    await mockApp(page, { freeBytes: 300e6 });
    await page.goto("/");
    await page.getByRole("button", { name: "Get started" }).click();
    await expect(page.getByText(/only 300 MB is free/)).toBeVisible();
    await expect(
      page.getByRole("button", { name: "Download 651 MB" }),
    ).toBeDisabled();
  });

  test("dark mode keeps the onboarding readable", async ({ page }) => {
    await page.emulateMedia({ colorScheme: "dark", reducedMotion: "reduce" });
    await mockApp(page);
    await page.goto("/");
    const panel = page.locator(".onboarding");
    await expect(panel).toBeVisible();
    const colors = await panel.evaluate((el) => {
      const style = getComputedStyle(el);
      const heading = getComputedStyle(el.querySelector("h1")!);
      const screen = getComputedStyle(el.querySelector(".onboarding-screen")!);
      return {
        bg: style.backgroundColor,
        ink: heading.color,
        animation: screen.animationName,
      };
    });
    // The app's dark tokens: a dark surface with light text.
    const luminance = (rgb: string) => {
      const [r, g, b] = rgb.match(/\d+/g)!.map(Number);
      return (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255;
    };
    expect(luminance(colors.bg)).toBeLessThan(0.2);
    expect(luminance(colors.ink)).toBeGreaterThan(0.75);
    expect(colors.animation).toBe("none");
  });
});

test.describe("folder sharing", () => {
  test("is offered in the desktop app", async ({ page }) => {
    await mockApp(page);
    await page.goto("/");
    await expect(page.getByText("Share folder")).toHaveCount(1);
  });
  test.describe("on an iPhone", () => {
    test.use({
      userAgent: "Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X)",
    });
    test("is hidden, because iOS has no folder picker here", async ({
      page,
    }) => {
      await mockApp(page);
      await page.goto("/");
      await expect(page.getByLabel("Message Flare")).toHaveCount(1);
      await expect(page.getByText("Share folder")).toHaveCount(0);
    });
  });
});

test.describe("a new desktop user with no Flare server", () => {
  const offer = (page: Page) =>
    page.getByRole("region", { name: "Choose where Flare runs" });
  const desktop = (page: Page, options: MockOptions = {}) =>
    mockApp(page, { runtime: "http", ...options });
  const settings = (page: Page) =>
    page.evaluate(() => (window as any).mockState.snapshot.settings);
  const old = [{ id: "c", title: "Old chat", updatedAt: 1, messages: [] }];

  test("can set up a model on this computer", async ({ page }) => {
    await page.route(server, (route) => route.abort());
    await desktop(page);
    await page.goto("/");
    await expect(offer(page)).toBeVisible();
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await offer(page)
      .getByRole("button", { name: /Run a model on this computer/ })
      .click();
    await expect(
      page.getByRole("dialog", { name: "Your own AI, on this computer." }),
    ).toBeVisible();
    await page.getByRole("button", { name: "Get started" }).click();
    // Opening the guide changes nothing: no download, and still the server.
    await expect(
      page.getByRole("button", { name: "Download 651 MB" }),
    ).toBeVisible();
    expect((await settings(page)).runtime).toBe("http");
    expect(
      await page.evaluate(() => (window as any).mockState.entry.download),
    ).toBeNull();

    await page.getByRole("button", { name: "Download 651 MB" }).click();
    await expect(
      page.getByText("You can use other apps in the meantime."),
    ).toBeVisible();
    await expect(page.getByText("If you switch apps")).toHaveCount(0);
    await page.getByRole("button", { name: /Say hi/ }).click();
    await expect(page.getByText("Model runs on this device")).toBeVisible();
    expect((await settings(page)).runtime).toBe("native");
  });

  test("is led back to a download that was interrupted", async ({ page }) => {
    await page.route(server, (route) => route.abort());
    await desktop(page, { compact: true, partial: 121e6 });
    await page.goto("/");
    await offer(page)
      .getByRole("button", { name: /Run a model on this computer/ })
      .click();
    await page.getByRole("button", { name: "Get started" }).click();
    const partial = page.getByRole("radio", { name: /Qwen3 Compact/ });
    await expect(partial).toBeChecked();
    await expect(page.getByText("121 MB already downloaded")).toHaveCount(1);
    await expect(
      page.getByRole("button", { name: "Resume download" }),
    ).toBeVisible();
    // It is a suggestion: another model can still be picked.
    await page.locator(".model-card", { hasText: "Recommended" }).click();
    await expect(
      page.getByRole("button", { name: "Download 651 MB" }),
    ).toBeVisible();
  });

  for (const height of [820, 600]) {
    for (const colorScheme of ["light", "dark"] as const) {
      // 1200x820 is the app's default window; 600 is its smallest height.
      test(`the Download button is on screen at 1200x${height} (${colorScheme})`, async ({
        page,
      }) => {
        await page.setViewportSize({ width: 1200, height });
        await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
        await page.route(server, (route) => route.abort());
        await desktop(page, { compact: true });
        await page.goto("/");
        await offer(page)
          .getByRole("button", { name: /Run a model on this computer/ })
          .click();
        await expect(
          page.getByRole("button", { name: "Get started" }),
        ).toBeInViewport({ ratio: 1 });
        await page.getByRole("button", { name: "Get started" }).click();
        await expect(page.getByRole("radio")).toHaveCount(3);
        await expect(
          page.getByRole("button", { name: "Download 651 MB" }),
        ).toBeInViewport({ ratio: 1 });
        await expect(page.getByRole("button", { name: "Skip" })).toBeInViewport(
          { ratio: 1 },
        );
        // The list scrolls inside the panel, and both of its ends are reachable.
        const body = page.locator(".onboarding-body");
        for (const [edge, target] of [
          [0, page.locator("#onboarding-title")],
          [1e6, page.locator(".onboarding-hints")],
        ] as const) {
          await body.evaluate((el, top) => el.scrollTo(0, top), edge);
          await expect(target).toBeInViewport({ ratio: 1 });
        }
      });
    }
  }

  test("can connect to a server, skip the guide, or say not now", async ({
    page,
  }) => {
    await page.route(server, (route) => route.abort());
    await desktop(page);
    for (const choice of ["server", "guide", "not now"]) {
      await page.goto("/");
      await page.evaluate(() => localStorage.clear());
      await page.reload();
      await expect(offer(page)).toBeVisible();
      if (choice === "not now") {
        await page.getByRole("button", { name: "Not now" }).click();
      } else {
        if (choice === "server") {
          await page
            .getByRole("button", { name: /Connect to a Flare server/ })
            .click();
        } else {
          await page
            .getByRole("button", { name: /Run a model on this computer/ })
            .click();
          await page.getByRole("button", { name: "Skip to Settings" }).click();
        }
        await expect(
          page.getByRole("heading", { name: "A home for your AI." }),
        ).toBeVisible();
      }
      await expect(offer(page)).toHaveCount(0);
      expect((await settings(page)).runtime).toBe("http");
      // The choice is remembered.
      await page.reload();
      await expect(page.getByText("Local server offline")).toBeVisible();
      await expect(offer(page)).toHaveCount(0);
      await expect(page.getByText("Make room for an idea")).toBeVisible();
    }
  });

  test("sees no offer until the server is known to be offline", async ({
    page,
  }) => {
    let answer = () => {};
    const waiting = new Promise<void>((resolve) => (answer = resolve));
    await page.route(server, async (route) => {
      await waiting;
      await route.abort();
    });
    await desktop(page);
    await page.goto("/");
    await expect(page.getByText("Connecting to Flare…")).toBeVisible();
    await expect(page.getByText("Make room for an idea")).toBeVisible();
    await expect(offer(page)).toHaveCount(0);
    answer();
    await expect(offer(page)).toBeVisible();
  });

  test("sees no offer while a saved address is still being checked", async ({
    page,
  }) => {
    // The default address is checked, then dropped for the saved one.
    await page.route(server, () => {});
    await page.route("http://127.0.0.1:9999/v1/models", () => {});
    await desktop(page, { endpoint: "http://127.0.0.1:9999" });
    const second = page.waitForRequest("http://127.0.0.1:9999/v1/models");
    await page.goto("/");
    await second;
    await page.waitForTimeout(300);
    await expect(page.getByText("Connecting to Flare…")).toBeVisible();
    await expect(offer(page)).toHaveCount(0);
  });

  test("sees no offer when the server answers", async ({ page }) => {
    await page.route(server, (route) =>
      route.fulfill({ json: { data: [{ id: "flare-local" }] } }),
    );
    await desktop(page);
    await page.goto("/");
    await expect(page.getByText("Local server connected")).toBeVisible();
    await expect(offer(page)).toHaveCount(0);
  });

  for (const [who, options] of [
    ["with a conversation", { conversations: old }],
    ["with a chosen model", { modelPath: "/data/m.gguf" }],
  ] as const)
    test(`is not mistaken for someone ${who}`, async ({ page }) => {
      await page.route(server, (route) => route.abort());
      await desktop(page, options as MockOptions);
      await page.goto("/");
      await expect(page.getByText("Local server offline")).toBeVisible();
      await expect(offer(page)).toHaveCount(0);
    });

  for (const [device, userAgent] of [
    ["iPhone", "Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X)"],
    ["Android phone", "Mozilla/5.0 (Linux; Android 16; Pixel 9)"],
  ])
    test.describe(`on an ${device}`, () => {
      test.use({ userAgent });
      test("is a desktop-only offer", async ({ page }) => {
        await page.route(server, (route) => route.abort());
        await desktop(page);
        await page.goto("/");
        await expect(page.getByText("Local server offline")).toHaveCount(1);
        await expect(offer(page)).toHaveCount(0);
      });
    });
});

test.describe("a server started after the app", () => {
  test.beforeEach(async ({ page }) => page.clock.install());
  /** A server that can be started, and counts the checks it gets. */
  async function mockServer(page: Page, up = false) {
    const state = { up, hold: false, checks: 0 };
    await page.route(server, async (route) => {
      state.checks++;
      if (state.hold) return;
      if (state.up)
        await route.fulfill({ json: { data: [{ id: "flare-local" }] } });
      else await route.abort();
    });
    return state;
  }
  const choices = (page: Page) => page.getByText("Choose where Flare runs");
  const setVisibility = (page: Page, value: "visible" | "hidden") =>
    page.evaluate((value) => {
      Object.defineProperty(document, "visibilityState", {
        value,
        configurable: true,
      });
      document.dispatchEvent(new Event("visibilitychange"));
    }, value);
  const focus = (page: Page) =>
    page.evaluate(() => window.dispatchEvent(new Event("focus")));

  test("is found by the slow retry, and the setup choices go away", async ({
    page,
  }) => {
    const flare = await mockServer(page);
    await mockApp(page, { runtime: "http" });
    await page.goto("/");
    await expect(choices(page)).toBeVisible();
    flare.up = true;
    await page.clock.runFor(16_000);
    await expect(page.getByText("Local server connected")).toBeVisible();
    await expect(choices(page)).toHaveCount(0);
    // Once connected, it stops asking.
    const { checks } = flare;
    await page.clock.runFor(60_000);
    await focus(page);
    expect(flare.checks).toBe(checks);
  });

  for (const event of ["focus", "visible"])
    test(`is found when the window gets ${event}`, async ({ page }) => {
      const flare = await mockServer(page);
      await mockApp(page, { runtime: "http" });
      await page.goto("/");
      await expect(choices(page)).toBeVisible();
      flare.up = true;
      if (event === "focus") await focus(page);
      else await setVisibility(page, "visible");
      await expect(page.getByText("Local server connected")).toBeVisible();
      await expect(choices(page)).toHaveCount(0);
    });

  test("is rechecked quietly, one check at a time, and not while hidden", async ({
    page,
  }) => {
    const flare = await mockServer(page);
    await mockApp(page, { runtime: "http" });
    await page.goto("/");
    await expect(choices(page)).toBeVisible();

    await setVisibility(page, "hidden");
    let { checks } = flare;
    await page.clock.runFor(60_000);
    expect(flare.checks).toBe(checks);

    // A recheck that hangs keeps showing offline, and nothing joins it.
    flare.hold = true;
    await setVisibility(page, "visible");
    await expect.poll(() => flare.checks).toBe(++checks);
    await focus(page);
    await focus(page);
    await expect(page.getByText("Local server offline")).toBeVisible();
    await expect(page.getByText("Connecting to Flare…")).toHaveCount(0);
    await expect(choices(page)).toBeVisible();
    expect(flare.checks).toBe(checks);

    // It gives up after 5 s, and the next retry comes later.
    await page.clock.runFor(5_100);
    await page.clock.runFor(16_000);
    await expect.poll(() => flare.checks).toBe(checks + 1);
    await expect(choices(page)).toBeVisible();
  });

  test("is not looked for when a model runs on the device", async ({
    page,
  }) => {
    const flare = await mockServer(page);
    await mockApp(page, { modelPath: "/data/m.gguf" });
    await page.goto("/");
    await expect(page.getByLabel("Message Flare")).toBeVisible();
    // The default settings are checked once, before the saved ones load.
    const { checks } = flare;
    await page.clock.runFor(60_000);
    await focus(page);
    expect(flare.checks).toBe(checks);
  });
});

test.describe("an app that closed during replies", () => {
  const modelPath = "/models/big.gguf";
  const settings = { runtime: "native", modelPath };
  const task = (id: string, ending = "unknown-after-restart") => ({
    id,
    ownerDevice: "phone",
    conversationId: "c1",
    state: ending === "none" ? "completed" : "interrupted",
    attempt: 1,
    error: ending === "none" ? null : "Host restarted. Retry explicitly.",
    cancellation: ending,
    settings,
  });
  const conversations = [
    {
      id: "c1",
      title: "Cut off",
      updatedAt: 1,
      messages: [
        { id: "m1", role: "user", content: "Hello" },
        { id: "m2", role: "assistant", content: "Hi th", interrupted: true },
      ],
    },
  ];
  const note = (page: Page) => page.getByText("closed during the last two");
  async function open(page: Page, tasks: unknown[]) {
    await mockApp(page, { modelPath, conversations, tasks });
    await page.goto("/");
    await page.getByRole("button", { name: "Cut off", exact: true }).click();
    await expect(page.getByText("Host restarted.")).toBeVisible();
  }

  test("says so after two in a row, and still offers Retry", async ({
    page,
  }) => {
    await page.setViewportSize({ width: 1200, height: 700 });
    await open(page, [task("one"), task("two")]);
    await expect(note(page)).toBeVisible();
    await expect(note(page)).toContainText("If you didn’t close it yourself");
    await expect(page.getByRole("button", { name: "Retry" })).toBeEnabled();
    await page.getByRole("button", { name: "Open Settings" }).click();
    await expect(
      page.getByRole("heading", { name: "A home for your AI." }),
    ).toBeVisible();
  });

  test("says nothing after one, which may have been the user", async ({
    page,
  }) => {
    await open(page, [task("one", "none"), task("two")]);
    await expect(note(page)).toHaveCount(0);
    await expect(page.getByRole("button", { name: "Retry" })).toBeEnabled();
  });
});

test("the browser panel never shows onboarding", async ({ page }) => {
  await page.route("http://127.0.0.1:8080/v1/models", (route) =>
    route.fulfill({ json: { data: [{ id: "flare-local" }] } }),
  );
  await page.goto("/");
  await expect(
    page.getByRole("heading", { name: "What’s on your mind?" }),
  ).toBeVisible();
  await expect(page.locator(".onboarding")).toHaveCount(0);
});

test("the browser panel gets no setup offer when its server is offline", async ({
  page,
}) => {
  await page.route(server, (route) => route.abort());
  await page.goto("/");
  await expect(page.getByText("Local server offline")).toBeVisible();
  await expect(page.getByText("Choose where Flare runs")).toHaveCount(0);
});
