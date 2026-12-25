import { expect, it } from "vitest";
import { defaults, type Settings } from "../types";
import { closedTwice } from "./closed";
import type { Task } from "./contract";

const settings: Settings = {
  ...defaults,
  runtime: "native",
  modelPath: "/models/big.gguf",
};
const small: Settings = { ...settings, modelPath: "/models/small.gguf" };
let next = 0;
const task = (over: Partial<Task> = {}) =>
  ({
    id: String(next++),
    state: "interrupted",
    cancellation: "unknown-after-restart",
    settings,
    ...over,
  }) as Task;
const shown = (tasks: Task[], now = settings) =>
  closedTwice(tasks, tasks[tasks.length - 1], now);

it("needs two closings in a row with the model Retry would use", () => {
  expect(shown([task()])).toBe(false);
  expect(shown([task(), task()])).toBe(true);
  const finished = { state: "completed" as const, cancellation: "none" };
  expect(shown([task(), task({ ...finished, settings: small }), task()])).toBe(
    true,
  );
  expect(shown([task(), task({ ...finished, direct: true }), task()])).toBe(
    true,
  );
});
it.each<[string, Partial<Task>]>([
  ["finished", { state: "completed", cancellation: "none" }],
  ["failed", { state: "failed", cancellation: "none" }],
  ["was stopped", { state: "cancelled", cancellation: "confirmed" }],
  ["was interrupted by the app", { cancellation: "confirmed" }],
  ["was imported", { cancellation: "imported" }],
])("starts over when a reply %s", (_, over) => {
  expect(shown([task(), task(over)])).toBe(false);
  expect(shown([task(), task(over), task()])).toBe(false);
});
it("is about the latest reply, and goes away with the model", () => {
  const [first, second] = [task(), task()];
  expect(closedTwice([first, second], first, settings)).toBe(false);
  expect(shown([first, second], small)).toBe(false);
  expect(shown([first, second], { ...settings, runtime: "http" })).toBe(false);
});
