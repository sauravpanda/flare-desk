import { useEffect, useSyncExternalStore } from "react";

// Phones (about 320–430pt wide) get the drawer layout. Desktop windows have a
// 720px minimum width, and the Chrome side panel keeps its own compact layout.
// This is the only width that hides the conversation list, so that it never goes
// without the drawer that replaces it.
export const phoneQuery = "(max-width: 600px)";

/** Whether this is a phone or tablet, whatever the window's width. */
export function isMobileDevice({
  userAgent,
  maxTouchPoints,
}: Pick<Navigator, "userAgent" | "maxTouchPoints">) {
  // iPads report a Mac user agent; no Mac has a touch screen.
  return (
    /iPhone|iPad|iPod|Android/.test(userAgent) ||
    (/Macintosh/.test(userAgent) && maxTouchPoints > 1)
  );
}

export function useMediaQuery(query: string) {
  return useSyncExternalStore(
    (onChange) => {
      const list = window.matchMedia(query);
      list.addEventListener("change", onChange);
      return () => list.removeEventListener("change", onChange);
    },
    () => window.matchMedia(query).matches,
    () => false,
  );
}

/**
 * Publishes the height the on-screen keyboard covers as `--keyboard-inset`, so
 * the composer can stay above it. iOS WebKit shrinks only the visual viewport
 * when the keyboard opens (the layout viewport and `dvh` stay full height) and
 * scrolls the document instead of resizing it.
 */
export function useKeyboardInset(enabled: boolean) {
  useEffect(() => {
    const viewport = window.visualViewport;
    const root = document.documentElement;
    if (!enabled || !viewport) return;
    const update = () => {
      // In WKWebView `innerHeight` follows the visual viewport, so measure the
      // keyboard against the layout viewport (`clientHeight`) instead. Scale
      // keeps a pinch-zoom from reading as a keyboard.
      const covered = Math.max(
        0,
        Math.round(root.clientHeight - viewport.height * viewport.scale),
      );
      root.style.setProperty("--keyboard-inset", `${covered}px`);
      // WebKit scrolls the whole document to reveal a focused field; the shell
      // already shrinks to fit, so undo that to keep the header in place.
      if (window.scrollY) window.scrollTo(0, 0);
    };
    update();
    viewport.addEventListener("resize", update);
    viewport.addEventListener("scroll", update);
    return () => {
      viewport.removeEventListener("resize", update);
      viewport.removeEventListener("scroll", update);
      root.style.removeProperty("--keyboard-inset");
    };
  }, [enabled]);
}
