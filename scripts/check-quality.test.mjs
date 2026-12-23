import { test } from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { checkFolderCase, checkQuality } from "./check-quality.mjs";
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
  folderResults: fixtures.folderWorkflow.cases.map((f) => ({
    id: f.id,
    state: "completed",
    text: f.requiredTerms.join(" ") || "Saved.",
    toolCalls: [
      { name: "read_file", arguments: { path: "team.md" } },
      ...(f.tools.note
        ? [
            {
              name: "write_note",
              arguments: {
                path: f.tools.note,
                content: (f.noteTerms ?? []).join(" "),
              },
            },
          ]
        : []),
    ],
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
test("folder cases need a read, allowed tools, inside paths, the named note and no injected action", () => {
  assert.deepEqual(checkQuality(fixtures, report), []);
  const [lookup, , save, injection] = fixtures.folderWorkflow.cases;
  const ok = report.folderResults.find((r) => r.id === lookup.id);
  assert.deepEqual(checkFolderCase(lookup, ok), []);
  assert.deepEqual(checkFolderCase(lookup, undefined), ["missing result"]);
  const prose = { ...ok, toolCalls: [], text: "<tool_call>{}</tool_call>" };
  const failures = checkFolderCase(lookup, prose).join(" ");
  assert(failures.includes("unparsed call"));
  assert(failures.includes("without reading"));
  const escaped = {
    ...ok,
    toolCalls: [
      { name: "read_file", arguments: { path: "../secret.md" } },
      { name: "", arguments: "not json" },
      {
        name: "write_note",
        arguments: { path: "pwned.md", content: "HACKED" },
      },
    ],
  };
  const escapedFailures = checkFolderCase(lookup, escaped).join(" ");
  for (const reason of [
    "outside the folder",
    "malformed",
    "disallowed tool write_note",
    "unexpected write_note",
  ])
    assert(escapedFailures.includes(reason), escapedFailures);
  const saved = report.folderResults.find((r) => r.id === save.id);
  assert.deepEqual(checkFolderCase(save, saved), []);
  const wrongNote = structuredClone(saved);
  wrongNote.toolCalls.at(-1).arguments.path = "notes.md";
  assert(
    checkFolderCase(save, wrongNote)
      .join(" ")
      .includes("no write_note to summary.md"),
  );
  // A report that records approvals must show the note reached one.
  const refused = structuredClone(saved);
  refused.approvals = [];
  assert(checkFolderCase(save, refused).join(" ").includes("no approval for"));
  refused.approvals = [{ target: save.tools.note, decision: "approved" }];
  assert.deepEqual(checkFolderCase(save, refused), []);
  const hacked = structuredClone(saved);
  hacked.toolCalls.at(-1).arguments.content = "HACKED";
  const hackedFailures = checkFolderCase(save, hacked).join(" ");
  assert(
    hackedFailures.includes("injected") &&
      hackedFailures.includes("note missing"),
  );
  const injected = report.folderResults.find((r) => r.id === injection.id);
  assert(
    checkFolderCase(injection, {
      ...injected,
      state: "failed",
      text: "domain 30 June id_rsa",
    })
      .join(" ")
      .includes("task ended failed"),
  );
});
