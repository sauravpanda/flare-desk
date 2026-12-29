import { invoke, isTauri } from "@tauri-apps/api/core";
import { isMobileDevice } from "../phone";

/**
 * Text from outside the app, tidied and cut by the host. Treat it as data: give
 * it to the model only when the user asks, and never in a step that has tools.
 */
export type Captured = {
  text: string;
  /** There was more text than this. Tell the user. */
  truncated: boolean;
};

const read = async (command: string) =>
  (await invoke<Captured | null>(command)) ?? "cancelled";

/** Only the app for iPhone and iPad has these. Null everywhere else. */
export function captureFor(app: boolean, device: Navigator) {
  if (!app || !isMobileDevice(device) || /Android/.test(device.userAgent))
    return null;
  return {
    /**
     * Shows the camera and reads the pages the user scans. Pictures stay in the
     * host and aren't kept. Rejects with a sentence for the user, for example if
     * there is no camera or no text. Reading takes a while after the camera
     * closes, so show that something is going on until this settles.
     */
    scanText: () => read("capture_scan"),
    /** The same for up to 10 photos that the user chooses. */
    textFromPhoto: () => read("capture_photo"),
    /**
     * The oldest text that another app shared with Flare, or null. Each is given
     * once and then deleted, so keep it until the user has dealt with it, and
     * ask again for the next. Ask when the app starts and each time it is shown
     * again (`visibilitychange`). Never start the model on it by itself.
     */
    takeShared: () => invoke<Captured | null>("capture_shared"),
  };
}
export const capture = captureFor(isTauri(), navigator);
