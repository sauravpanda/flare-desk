import { invoke, isTauri } from "@tauri-apps/api/core";

// Typed bindings for the phone plugin (plugins/tauri-plugin-phone). They mirror
// the Rust `models.rs` shapes; the developer screen is their only caller today.

export type PhoneStatus = {
  supported: boolean;
  serviceEnabled: boolean;
  apiLevel: number;
  canScreenshot: boolean;
  foregroundPackage?: string;
};
export type TreeOptions = {
  maxDepth?: number;
  maxNodes?: number;
  maxTextChars?: number;
  visibleOnly?: boolean;
};
export type Bounds = {
  left: number;
  top: number;
  right: number;
  bottom: number;
};
export type PhoneNode = {
  id: number;
  parent: number | null;
  depth: number;
  class: string;
  text?: string;
  description?: string;
  resourceId?: string;
  hint?: string;
  bounds: Bounds;
  clickable: boolean;
  longClickable: boolean;
  editable: boolean;
  focusable: boolean;
  focused: boolean;
  scrollable: boolean;
  checkable: boolean;
  checked: boolean;
  selected: boolean;
  enabled: boolean;
  password: boolean;
};
export type PhoneTree = {
  generation: number;
  package?: string;
  screen: { width: number; height: number };
  nodes: PhoneNode[];
  truncated: boolean;
};
export type Target =
  { kind: "point"; x: number; y: number } | { kind: "node"; id: number };
/**
 * Actions on the screen name the read they were decided from; the service
 * refuses one that is not the latest, was used already, or no longer matches.
 */
export type Tap = { target: Target; generation: number; longPress?: boolean };
export type TypeText = {
  text: string;
  node: number;
  generation: number;
  append?: boolean;
};
export type Swipe = {
  from: { x: number; y: number };
  to: { x: number; y: number };
  generation: number;
  durationMs?: number;
};
export type Press =
  { key: "back"; generation: number } | { key: "home" | "recents" };
export type Screenshot = {
  width: number;
  height: number;
  mime: string;
  base64: string;
};
export type ActionResult = { performed: boolean; detail?: string };

/**
 * Only the Android app has a phone to act on, and only debug builds let the
 * webview call the plugin (the `phone-dev` capability is left out of release
 * builds), so the developer screen is gated the same way here.
 */
export const phoneControl =
  isTauri() &&
  /Android/i.test(navigator.userAgent) &&
  import.meta.env.TAURI_ENV_DEBUG === "true"
    ? {
        status: () => invoke<PhoneStatus>("plugin:phone|status"),
        requestPermission: () =>
          invoke<void>("plugin:phone|request_permission"),
        tree: (options?: TreeOptions) =>
          invoke<PhoneTree>("plugin:phone|tree", { options }),
        screenshot: (options?: { maxDimension?: number; quality?: number }) =>
          invoke<Screenshot>("plugin:phone|screenshot", { options }),
        tap: (tap: Tap) => invoke<ActionResult>("plugin:phone|tap", { tap }),
        typeText: (input: TypeText) =>
          invoke<ActionResult>("plugin:phone|type_text", { input }),
        swipe: (swipe: Swipe) =>
          invoke<ActionResult>("plugin:phone|swipe", { swipe }),
        press: (press: Press) =>
          invoke<ActionResult>("plugin:phone|press", { press }),
        launch: (pkg: string) =>
          invoke<ActionResult>("plugin:phone|launch", { package: pkg }),
      }
    : null;

/** One line per node, the way the developer screen and logs show a tree. */
export function describeNode(node: PhoneNode) {
  const label = node.password
    ? "••••"
    : (node.text ?? node.description ?? "").replace(/\s+/g, " ");
  const flags = [
    node.clickable && "clickable",
    node.editable && "editable",
    node.focused && "focused",
    node.scrollable && "scrollable",
    node.checkable && (node.checked ? "checked" : "unchecked"),
    !node.enabled && "disabled",
  ].filter(Boolean);
  const { left, top, right, bottom } = node.bounds;
  return `${"  ".repeat(Math.min(node.depth, 12))}#${node.id} ${node.class}${
    label ? ` “${label}”` : ""
  }${flags.length ? ` [${flags.join(", ")}]` : ""} @${left},${top}-${right},${bottom}`;
}
