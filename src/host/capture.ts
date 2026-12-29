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
  /** Pages or photos in which no text was found. Tell the user if there are any. */
  empty: number;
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
  };
}
export const capture = captureFor(isTauri(), navigator);
