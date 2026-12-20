import { useEffect, useSyncExternalStore } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";

/** What the user chose in Settings. */
export type Appearance = "system" | "light" | "dark";
/** What the page actually draws. */
export type Theme = "light" | "dark";

export const appearances: readonly Appearance[] = ["system", "light", "dark"];
export const darkQuery = "(prefers-color-scheme: dark)";
/**
 * A copy of the saved choice that `public/theme-init.js` reads synchronously
 * before first paint. Settings in the host stay the source of truth; the host
 * loads asynchronously, too late to avoid a flash of the wrong theme.
 */
export const appearanceKey = "flare-desk:appearance";
/** The canvas colour of each theme, for `<meta name="theme-color">`. Keep in
 *  step with `--surface-canvas` in styles.css and `public/theme-init.js`. */
export const themeColors: Record<Theme, string> = {
  light: "#fafbf7",
  dark: "#131612",
};

export function parseAppearance(value: unknown): Appearance {
  return appearances.includes(value as Appearance)
    ? (value as Appearance)
    : "system";
}

export function resolveTheme(
  appearance: Appearance,
  systemPrefersDark: boolean,
): Theme {
  if (appearance === "system") return systemPrefersDark ? "dark" : "light";
  return appearance;
}

type Store = Pick<Storage, "getItem" | "setItem">;

export function readAppearance(storage: Store | undefined) {
  try {
    return parseAppearance(storage?.getItem(appearanceKey));
  } catch {
    return "system";
  }
}

export function rememberAppearance(
  storage: Store | undefined,
  appearance: Appearance,
) {
  try {
    storage?.setItem(appearanceKey, appearance);
  } catch {
    // Storage may be full or blocked; the host still has the saved setting.
  }
}

/**
 * Puts a resolved theme on the document: `data-theme` drives the CSS tokens,
 * `color-scheme` makes native controls and scrollbars match, and the meta
 * theme colour tints browser and OS chrome.
 */
export function applyTheme(root: HTMLElement, theme: Theme) {
  root.dataset.theme = theme;
  root.style.colorScheme = theme;
  const meta = root.ownerDocument.querySelector<HTMLMetaElement>(
    'meta[name="theme-color"]',
  );
  meta?.setAttribute("content", themeColors[theme]);
}

function subscribeToSystem(onChange: () => void) {
  const list = window.matchMedia(darkQuery);
  list.addEventListener("change", onChange);
  return () => list.removeEventListener("change", onChange);
}

/** The theme for an appearance, following live system changes for "system". */
export function useTheme(appearance: Appearance): Theme {
  const systemDark = useSyncExternalStore(
    subscribeToSystem,
    () => window.matchMedia(darkQuery).matches,
    () => false,
  );
  const theme = resolveTheme(appearance, systemDark);
  useEffect(() => {
    applyTheme(document.documentElement, theme);
  }, [theme]);
  useEffect(() => {
    rememberAppearance(window.localStorage, appearance);
    // Desktop title bar, iOS status bar and sheets. The browser has none.
    if (isTauri())
      void invoke("desk_appearance", {
        theme: appearance === "system" ? null : appearance,
      }).catch(() => undefined);
  }, [appearance]);
  return theme;
}
