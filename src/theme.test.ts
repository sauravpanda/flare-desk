import { describe, expect, it } from "vitest";
import css from "./styles.css?raw";
import initScript from "../public/theme-init.js?raw";
import {
  appearanceKey,
  applyTheme,
  parseAppearance,
  readAppearance,
  rememberAppearance,
  resolveTheme,
  themeColors,
} from "./theme";
import { restore } from "./storage";

function memoryStorage() {
  const data = new Map<string, string>();
  return {
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => void data.set(key, value),
  };
}

describe("theme resolution", () => {
  it("follows the system only for the System appearance", () => {
    expect(resolveTheme("system", false)).toBe("light");
    expect(resolveTheme("system", true)).toBe("dark");
    expect(resolveTheme("light", true)).toBe("light");
    expect(resolveTheme("dark", false)).toBe("dark");
  });
  it("treats missing or unknown values as System", () => {
    expect(parseAppearance(undefined)).toBe("system");
    expect(parseAppearance("sepia")).toBe("system");
    expect(parseAppearance(2)).toBe("system");
    expect(parseAppearance("dark")).toBe("dark");
  });
});

describe("appearance persistence", () => {
  it("remembers the choice for the pre-paint script", () => {
    const storage = memoryStorage();
    expect(readAppearance(storage)).toBe("system");
    rememberAppearance(storage, "dark");
    expect(storage.getItem(appearanceKey)).toBe("dark");
    expect(readAppearance(storage)).toBe("dark");
    // The pre-paint script reads the same key.
    expect(initScript).toContain(JSON.stringify(appearanceKey));
  });
  it("survives storage that throws", () => {
    const broken = {
      getItem: () => {
        throw new Error("blocked");
      },
      setItem: () => {
        throw new Error("full");
      },
    };
    expect(readAppearance(broken)).toBe("system");
    expect(() => rememberAppearance(broken, "light")).not.toThrow();
  });
  it("keeps the saved appearance in settings and defaults older ones", () => {
    expect(restore(JSON.stringify({ settings: {} })).settings.appearance).toBe(
      undefined,
    );
    expect(
      restore(JSON.stringify({ settings: { appearance: "light" } })).settings
        .appearance,
    ).toBe("light");
  });
});

describe("applying a theme", () => {
  it("sets data-theme, color-scheme and the theme colour", () => {
    const meta = { content: "", setAttribute: (_: string, v: string) => 0 };
    meta.setAttribute = (_name, value) => {
      meta.content = value;
      return 0;
    };
    const root = {
      dataset: {} as Record<string, string>,
      style: { colorScheme: "" },
      ownerDocument: { querySelector: () => meta },
    };
    applyTheme(root as unknown as HTMLElement, "dark");
    expect(root.dataset.theme).toBe("dark");
    expect(root.style.colorScheme).toBe("dark");
    expect(meta.content).toBe(themeColors.dark);
    applyTheme(root as unknown as HTMLElement, "light");
    expect(meta.content).toBe(themeColors.light);
  });
});

// Token checks against the stylesheet itself.
function block(selector: string) {
  const start = css.indexOf(`${selector} {`);
  expect(start, selector).toBeGreaterThanOrEqual(0);
  const body = css.slice(start, css.indexOf("}", start));
  return Object.fromEntries(
    [...body.matchAll(/(--[\w-]+):\s*([^;]+);/g)].map((m) => [m[1], m[2]]),
  );
}
const light = block(":root");
const dark = block(':root[data-theme="dark"]');
const systemDark = block(':root:not([data-theme="light"])');

function luminance(hex: string) {
  const [r, g, b] = [1, 3, 5].map((i) => {
    const c = parseInt(hex.slice(i, i + 2), 16) / 255;
    return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}
function contrast(a: string, b: string) {
  const [x, y] = [luminance(a), luminance(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
}

describe("design tokens", () => {
  it("defines the same dark palette for data-theme and the system query", () => {
    expect(systemDark).toEqual(dark);
    expect(Object.keys(dark).sort()).toEqual(Object.keys(light).sort());
  });
  it("matches the theme colours used for browser and OS chrome", () => {
    expect(light["--surface-canvas"]).toBe(themeColors.light);
    expect(dark["--surface-canvas"]).toBe(themeColors.dark);
    expect(initScript).toContain(themeColors.light);
    expect(initScript).toContain(themeColors.dark);
  });
  it("uses tokens instead of raw colours outside the token blocks", () => {
    const rules = css.slice(css.indexOf("html,\nbody"));
    expect(rules.match(/#[0-9a-f]{3,8}\b|rgba?\(/gi)).toBeNull();
  });
  const surfaces = [
    "--surface-sunken",
    "--surface-canvas",
    "--surface-raised",
    "--surface-overlay",
    "--surface-drawer",
    "--surface-muted",
    "--surface-hover",
    "--surface-selected",
    "--surface-accent-soft",
    "--control-selected",
  ];
  const text = [
    "--text-strong",
    "--text",
    "--text-secondary",
    "--text-muted",
    "--accent",
    "--link",
  ];
  for (const [name, palette] of [
    ["light", light],
    ["dark", dark],
  ] as const) {
    it(`meets WCAG AA for text in the ${name} theme`, () => {
      const failures: string[] = [];
      const check = (fg: string, bg: string, min = 4.5) => {
        const ratio = contrast(palette[fg], palette[bg]);
        if (ratio < min) failures.push(`${fg} on ${bg}: ${ratio.toFixed(2)}`);
      };
      for (const fg of text) for (const bg of surfaces) check(fg, bg);
      check("--code-text", "--code-surface");
      check("--on-accent", "--accent-fill");
      check("--warning-text", "--warning-surface");
      check("--danger-text", "--surface-overlay");
      check("--text-muted", "--surface-neutral");
      // Focus rings and accent fills are UI components: 3:1.
      for (const bg of surfaces) check("--focus-ring", bg, 3);
      check("--accent-fill", "--surface-canvas", 3);
      expect(failures).toEqual([]);
    });
  }
});
