import { describe, expect, it } from "vitest";
import { isMobileDevice } from "./phone";

const mac =
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15";

describe("isMobileDevice", () => {
  it.each([
    ["iPhone", "Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X)", 5],
    ["Android", "Mozilla/5.0 (Linux; Android 16; Pixel 9)", 5],
    ["iPad with a Mac user agent", mac, 5],
  ])("recognizes %s", (_, userAgent, maxTouchPoints) => {
    expect(isMobileDevice({ userAgent, maxTouchPoints })).toBe(true);
  });
  it.each([
    ["Mac", mac, 0],
    ["Windows touch laptop", "Mozilla/5.0 (Windows NT 10.0; Win64; x64)", 10],
  ])("does not match a %s", (_, userAgent, maxTouchPoints) => {
    expect(isMobileDevice({ userAgent, maxTouchPoints })).toBe(false);
  });
});
