import assert from "node:assert/strict";
import test from "node:test";
import { linesOf, summary } from "./phone-context.mjs";

const memory = (highest, leastLeft) => ({
  highest: highest * 2 ** 20,
  leastLeft: leastLeft * 2 ** 20,
  longestGapMs: 12,
});
const phone = {
  step: "phone",
  heat: "nominal",
  battery: "charging",
  lowPower: false,
  physicalMemory: 8192 * 2 ** 20,
};
const answered = (prompt, round, firstTextMs) => ({
  step: "answered",
  prompt,
  round,
  promptTokens: prompt === "short" ? 26 : 440,
  replyTokens: 64,
  firstTextMs,
  replySpeed: 21.04,
  memory: memory(300, 5000 - round),
});
const stopped = (during, slowestMs, missed = 0) => ({
  step: "stopped",
  during,
  slowestMs,
  tries: 5,
  missed,
  memory: memory(300, 5000),
});
const run = [
  phone,
  { step: "loaded", model: "Tiny", context: 1024 },
  answered("short", 1, 900),
  answered("short", 2, 120),
  answered("full", 1, 2100),
  answered("full", 2, 2000),
  stopped("reading", 812.4),
  stopped("writing", 48.2),
  phone,
  { step: "done" },
];

test("a line that was cut off when the app ended is left out", () => {
  const text = `{"step":"phone"}\n{"step":"done"}\n{"step":"answ`;
  assert.deepEqual(linesOf(text), [{ step: "phone" }, { step: "done" }]);
});

test("the table shows both waits, the least memory left and the slowest stops", () => {
  const text = summary(run);
  assert.match(
    text,
    /\| Tiny \| 1,024 \| short, 26 \| 300 \| 4,998 \| 0\.90 \/ 0\.12 \| 21 \|  \|/,
  );
  assert.match(
    text,
    /\| Tiny \| 1,024 \| full, 440 \| 300 \| 4,998 \| 2\.10 \/ 2\.00 \| 21 \| 812 \/ 48 \|/,
  );
  assert.match(text, /Heat: nominal\. Battery: charging\./);
});

test("a run that ended early or was paused is never a measurement", () => {
  const text = summary(run.slice(0, 5));
  assert.match(text, /\| Tiny \| 1,024 \| not finished \|/);
  assert.match(text, /did not finish:\*\* the app ended first/);
  const failed = summary([phone, { step: "failed", error: "no model" }]);
  assert.match(failed, /did not finish:\*\* no model/);
  const paused = structuredClone(run);
  paused[4].memory.longestGapMs = 40_000;
  assert.match(summary(paused), /\| 1,024 \| iOS suspended the app \|/);
  assert.doesNotMatch(summary(paused), /full, 440/);
});
