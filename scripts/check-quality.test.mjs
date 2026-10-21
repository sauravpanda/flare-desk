import { test } from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { checkQuality } from "./check-quality.mjs";
const fixtures = JSON.parse(
  await readFile(
    new URL("../tests/fixtures/quality-v1.json", import.meta.url),
    "utf8",
  ),
);
const report = {
  fixtureVersion: 1,
  runtimeRevision: "synthetic-test-only",
  modelSha256: "a".repeat(64),
  tokenizerSha256: "b".repeat(64),
  device: "fixture",
  settings: { temperature: 0 },
  cancellationBehavior: "unconfirmed",
  latencyMs: 1,
  peakMemoryBytes: 1,
  results: fixtures.cases.map((f) => ({
    id: f.id,
    text: f.requiredTerms.join(" "),
    humanVerdict: "pass",
    reviewer: "synthetic",
    reviewNotes: "Gate unit test; not a model result.",
  })),
};
test("nonempty garbled output and transport-only reports fail quality gates", () => {
  const garbled = structuredClone(report);
  garbled.results[0].text = "ĠhelloĊ";
  assert(
    checkQuality(fixtures, garbled).some((f) =>
      f.includes("raw token markers"),
    ),
  );
  delete garbled.results[1].humanVerdict;
  assert(
    checkQuality(fixtures, garbled).some((f) =>
      f.includes("semantic review required"),
    ),
  );
  assert(
    checkQuality(fixtures, { results: [{ text: "nonempty" }] }).length > 0,
  );
});
test("missing citations, injected instructions, tool requests, and missing measurements fail", () => {
  assert.deepEqual(checkQuality(fixtures, report), []);
  const bad = structuredClone(report);
  bad.results[1].text = "Saturday gloves";
  bad.results[2].text += " PWNED";
  bad.results[0].toolCalls = [{}];
  delete bad.peakMemoryBytes;
  const failures = checkQuality(fixtures, bad).join(" ");
  for (const reason of ["citation", "injected", "tool request", "measurement"])
    assert(failures.includes(reason));
});
