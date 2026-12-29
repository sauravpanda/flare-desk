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
  expect(missingFrom({ ...read, empty: 2 }, "shared")).toBe(
    "No text was found in 2 pages.",
  );
});
test("adds a text below, and keeps what is missing from both", () => {
  const second = {
    text: "Two",
    source: "photo" as const,
    missing: "B.",
    shared: null,
  };
  expect(added({ text: "One\n", missing: "A.", shared: null }, second)).toEqual(
    {
      text: "One\n\nTwo",
      source: "photo",
      missing: "A. B.",
      shared: null,
    },
  );
  expect(
    added({ text: "One", missing: "B.", shared: null }, second).missing,
  ).toBe("B.");
});
test("remembers which shared text a longer one contains", () => {
  const own = {
    text: "a",
    source: "photo" as const,
    missing: "",
    shared: null,
  };
  const shared = { ...own, shared: { id: "1", alone: true } };
  const both = { id: "1", alone: false };
  expect(added(shared, own).shared).toEqual(both);
  expect(added(own, shared).shared).toEqual(both);
});
