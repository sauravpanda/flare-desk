import { afterEach, expect, it, vi } from "vitest";
const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke, isTauri: () => false }));
vi.stubGlobal("navigator", { userAgent: "", maxTouchPoints: 0 });
const { capture, captureFor } = await import("./capture");

const device = (userAgent: string, maxTouchPoints = 5) =>
  ({ userAgent, maxTouchPoints }) as Navigator;
const iphone = device("Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X)");
const mac = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)";

afterEach(() => invoke.mockReset());

it("exists only in the app on an iPhone or iPad", () => {
  expect(captureFor(true, iphone)).not.toBeNull();
  expect(captureFor(true, device(mac))).not.toBeNull();
  expect(captureFor(true, device(mac, 0))).toBeNull();
  expect(captureFor(true, device("(Linux; Android 16; Pixel 9)"))).toBeNull();
  expect(captureFor(false, iphone)).toBeNull();
  expect(capture).toBeNull();
});
it("returns the text, or that the user cancelled", async () => {
  const { scanText, textFromPhoto } = captureFor(true, iphone)!;
  const captured = { text: "Milk 1.20", truncated: false, empty: 0 };
  invoke.mockResolvedValueOnce(captured).mockResolvedValueOnce(null);
  await expect(scanText()).resolves.toEqual(captured);
  await expect(textFromPhoto()).resolves.toBe("cancelled");
  expect(invoke.mock.calls).toEqual([["capture_scan"], ["capture_photo"]]);
});
it("deletes shared text only when told to", async () => {
  const { nextShared, sharedDone } = captureFor(true, iphone)!;
  const shared = { id: "7", text: "Meet at noon", truncated: true, empty: 0 };
  invoke.mockResolvedValueOnce(shared).mockResolvedValue(null);
  await expect(nextShared()).resolves.toEqual(shared);
  expect(invoke.mock.calls).toEqual([["capture_shared"]]);
  await sharedDone(shared);
  expect(invoke).toHaveBeenLastCalledWith("capture_shared_done", { id: "7" });
  await expect(nextShared()).resolves.toBeNull();
});
it("passes on what went wrong", async () => {
  invoke.mockRejectedValueOnce("No text was found in the picture.");
  await expect(captureFor(true, iphone)!.scanText()).rejects.toBe(
    "No text was found in the picture.",
  );
});
