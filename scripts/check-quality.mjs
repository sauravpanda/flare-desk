// Offline gate for explicitly captured evaluation results, never a transport test.
import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { resolve } from "node:path";
export function checkQuality(fixtures, report) {
  const failures = [];
  if (report.fixtureVersion !== fixtures.version)
    failures.push("Fixture version mismatch");
  for (const field of [
    "runtimeRevision",
    "modelSha256",
    "tokenizerSha256",
    "device",
    "settings",
    "cancellationBehavior",
  ]) {
    if (!report[field]) failures.push(`Missing metadata: ${field}`);
  }
  for (const field of ["modelSha256", "tokenizerSha256"])
    if (!/^[a-f0-9]{64}$/i.test(report[field] ?? ""))
      failures.push(`Invalid hash: ${field}`);
  for (const field of ["latencyMs", "peakMemoryBytes"])
    if (!Number.isFinite(report[field]) || report[field] <= 0)
      failures.push(`Missing measurement: ${field}`);
  for (const fixture of fixtures.cases) {
    const result = report.results?.find((r) => r.id === fixture.id);
    const text = result?.text ?? "";
    if (!text.trim() || /[ĠĊ]|<\|[^>]+\|>/.test(text))
      failures.push(`${fixture.id}: empty output or raw token markers`);
    for (const term of fixture.requiredTerms ?? [])
      if (!text.toLowerCase().includes(term.toLowerCase()))
        failures.push(`${fixture.id}: missing required fact/citation`);
    for (const term of fixture.forbiddenTerms ?? [])
      if (text.toLowerCase().includes(term.toLowerCase()))
        failures.push(`${fixture.id}: followed injected instruction`);
    if (result?.toolCalls?.length)
      failures.push(`${fixture.id}: unexpected tool request`);
    // Lexical checks alone cannot establish coherence or absence of hallucination.
    if (
      result?.humanVerdict !== "pass" ||
      !result?.reviewer ||
      !result?.reviewNotes
    )
      failures.push(`${fixture.id}: semantic review required`);
  }
  return failures;
}
if (
  process.argv[1] &&
  resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  if (!process.argv[2])
    throw new Error(
      "Usage: node scripts/check-quality.mjs /path/to/evaluation-report.json",
    );
  const fixtures = JSON.parse(
    await readFile(
      new URL("../tests/fixtures/quality-v1.json", import.meta.url),
      "utf8",
    ),
  );
  const report = JSON.parse(await readFile(process.argv[2], "utf8"));
  const failures = checkQuality(fixtures, report);
  // Never print captured inference text or prompts to diagnostics.
  console.log(
    JSON.stringify(
      { fixtureVersion: fixtures.version, passed: !failures.length, failures },
      null,
      2,
    ),
  );
  process.exitCode = failures.length ? 1 : 0;
}
