import { expect, test, vi } from "vitest";
vi.stubGlobal("navigator", { userAgent: "", maxTouchPoints: 0 });
const { added, missingFrom } = await import("./text-capture");

test("names everything that is missing", () => {
  const read = { text: "a", truncated: false, empty: 0 };
  expect(missingFrom(read, "camera")).toBe("");
  expect(missingFrom({ ...read, empty: 1 }, "camera")).toBe(
    "No text was found in 1 page.",
  );
  expect(missingFrom({ ...read, truncated: true, empty: 2 }, "photo")).toBe(
    "There was more text. Only the first 12,000 characters are here. No text was found in 2 photos.",
  );
});
test("adds a text below, and keeps what is missing from both", () => {
  const second = { text: "Two", source: "photo" as const, missing: "B." };
  expect(added({ text: "One\n", missing: "A." }, second)).toEqual({
    text: "One\n\nTwo",
    source: "photo",
    missing: "A. B.",
  });
  expect(added({ text: "One", missing: "B." }, second).missing).toBe("B.");
});
