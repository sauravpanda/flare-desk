import { describe, expect, it } from "vitest";
import { fileList } from "./ToolActivity";

describe("fileList", () => {
  it("names a few files and counts the rest", () => {
    expect(fileList(["a.md"])).toBe("a.md");
    expect(fileList(["a.md", "b.md"])).toBe("a.md and b.md");
    expect(fileList(["a.md", "b.md", "c.md"])).toBe("a.md, b.md and c.md");
    expect(fileList(["a.md", "b.md", "c.md", "d.md"])).toBe(
      "a.md, b.md, c.md and 1 more file",
    );
  });
});
