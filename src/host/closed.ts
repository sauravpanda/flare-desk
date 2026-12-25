import type { Settings } from "../types";
import type { Task } from "./contract";

/**
 * Whether the app ended during the last two replies of the on-device model
 * that Retry would use, `task` being the latest. Once says little: the user
 * may have quit, or the computer restarted, and the records don't tell those
 * from a crash. Any other ending means the app survived this model.
 */
export function closedTwice(tasks: Task[], task: Task, settings: Settings) {
  if (settings.runtime !== "native" || !settings.modelPath) return false;
  const last = tasks
    .filter(
      (t) =>
        !t.direct &&
        t.settings.runtime === "native" &&
        t.settings.modelPath === settings.modelPath,
    )
    .slice(-2);
  return (
    last.length === 2 &&
    last[1].id === task.id &&
    last.every(
      (t) =>
        t.state === "interrupted" && t.cancellation === "unknown-after-restart",
    )
  );
}
