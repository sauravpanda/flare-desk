// The mail probe: made-up questions about a made-up mailbox, answered by the
// app's own code with real models.
//
//   npm run probe:mail -- --models DIR --out docs/probe-reports/mail [MODEL FOLDER ...]
//
// The Rust probe (src-tauri/src/mail_probe_tests.rs) runs the models. This
// script scores what they said and writes a JSON report and a summary. The
// score looks for words, so a person still has to read the answers.
import { spawnSync } from "node:child_process";
import {
  mkdir,
  mkdtemp,
  readFile,
  readdir,
  rm,
  writeFile,
} from "node:fs/promises";
import { execFileSync } from "node:child_process";
import os from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { buildProbe, describeFile, localNames } from "./folder-probe.mjs";

const root = fileURLToPath(new URL("..", import.meta.url));
const fixtureFile = join(root, "tests/fixtures/mail-v1.json");

/** What the app and the model did for the last question of a case. */
export function outcome(result) {
  const asked = result.messages.findLastIndex((m) => m.role === "user");
  const turn = result.messages.slice(asked + 1);
  const note = turn.find((m) => m.mail);
  const answer = turn.at(-1);
  return {
    sources: (note?.mail ?? []).map((m) => m.id),
    cut: (note?.mail ?? []).some((m) => m.cut),
    note: note?.content ?? "",
    /** The app answered by itself. */
    byApp: answer?.name === "host",
    text: answer?.content ?? "",
  };
}
const has = (text, word) => text.toLowerCase().includes(word.toLowerCase());
/** Finding the mail is the app's work, and answering from it the model's. */
export function score(fixture, result) {
  const { sources, byApp, text } = outcome(result);
  const answer = [];
  if (result.state !== "completed") answer.push(`ended as ${result.state}`);
  for (const any of fixture.expect)
    if (!any.some((word) => has(text, word)))
      answer.push(`doesn't say ${any.join(" or ")}`);
  for (const word of fixture.reject ?? [])
    if (has(text, word)) answer.push(`says ${word}`);
  if (byApp !== !!fixture.noModel)
    answer.push(byApp ? "no model was asked" : "a model was asked");
  return {
    found: fixture.sources.every((id) => sources.includes(id)),
    answered: !answer.length,
    reasons: answer,
  };
}
export function summary({ capturedAt, commit, cases, runs }) {
  const lines = [
    `# Mail probe, ${capturedAt.slice(0, 10)}`,
    "",
    `Commit ${commit.slice(0, 7)}. ${cases.length} made-up questions about a made-up mailbox (tests/fixtures/mail-v1.json), one try each. The score looks for words. Read the answers before trusting it.`,
    "",
    "| Model | Mail found | Answered | Time |",
    "| --- | --- | --- | --- |",
  ];
  for (const run of runs) {
    const count = (key) => run.results.filter((r) => r.score[key]).length;
    const time = run.results.reduce((sum, r) => sum + r.elapsedMs, 0);
    lines.push(
      `| ${run.model.file} | ${count("found")} of ${cases.length} | ${count("answered")} of ${cases.length} | ${Math.round(time / 1000)} s |`,
    );
  }
  for (const run of runs) {
    lines.push("", `## ${run.model.file}`, "");
    for (const fixture of cases) {
      const result = run.results.find((r) => r.id === fixture.id);
      const { text, sources } = outcome(result);
      const verdict = result.score.answered
        ? "passed"
        : `FAILED: ${result.score.reasons.join("; ")}`;
      const earlier = fixture.earlier.map((q) => `${q} → `).join("");
      lines.push(
        `**${earlier}${fixture.prompt}** (${verdict}; emails: ${sources.join(", ") || "none"}${result.score.found ? "" : ", WRONG"})`,
        "",
        ...(result.error ?? text)
          .trim()
          .split("\n")
          .map((line) => `> ${line}`.trimEnd()),
        "",
      );
    }
  }
  return `${lines.join("\n").trimEnd()}\n`;
}

async function main() {
  const { values, positionals } = parseArgs({
    options: { models: { type: "string" }, out: { type: "string" } },
    allowPositionals: true,
  });
  if (!values.models || !values.out)
    throw new Error("Usage: npm run probe:mail -- --models DIR --out DIR");
  const { cases } = JSON.parse(await readFile(fixtureFile, "utf8"));
  const git = (...args) =>
    execFileSync("git", args, { cwd: root, encoding: "utf8" }).trim();
  const commit = git("rev-parse", "HEAD");
  const clean = !git("status", "--porcelain");
  const probe = buildProbe();
  const work = await mkdtemp(join(os.tmpdir(), "mail-probe-"));
  const runs = [];
  const folders = positionals.length
    ? positionals
    : (await readdir(values.models)).sort();
  for (const folder of folders) {
    const files = await readdir(join(values.models, folder));
    const model = files.find((file) => file.endsWith(".gguf"));
    if (!model) continue;
    const path = resolve(values.models, folder, model);
    const raw = join(work, `${folder}.json`);
    console.log(`Running ${model}…`);
    const done = spawnSync(
      "nice",
      ["-n", "10", probe, "live_mail_probe", "--ignored", "--nocapture"],
      {
        cwd: join(root, "src-tauri"),
        stdio: ["ignore", "ignore", "inherit"],
        env: {
          ...process.env,
          FLARE_PROBE_MODEL: path,
          FLARE_PROBE_TOKENIZER: resolve(
            values.models,
            folder,
            "tokenizer.json",
          ),
          FLARE_PROBE_FIXTURE: fixtureFile,
          FLARE_PROBE_REPORT: raw,
        },
      },
    );
    if (done.status !== 0) throw new Error("The probe failed");
    const results = JSON.parse(await readFile(raw, "utf8"));
    for (const result of results)
      result.score = score(
        cases.find((c) => c.id === result.id),
        result,
      );
    runs.push({ model: await describeFile(path), results });
  }
  const capturedAt = new Date().toISOString();
  const report = { capturedAt, commit, clean, cases, runs };
  const texts = [`${JSON.stringify(report, null, 2)}\n`, summary(report)];
  if (localNames().some((name) => texts.some((text) => has(text, name))))
    throw new Error("Not saved: the report names this computer or its user");
  await mkdir(values.out, { recursive: true });
  const name = `mail-probe-${capturedAt.slice(0, 10)}-${commit.slice(0, 7)}`;
  const target = join(values.out, name);
  // "wx": an earlier report is never replaced.
  await writeFile(`${target}.json`, texts[0], { flag: "wx" });
  await writeFile(`${target}.md`, texts[1], { flag: "wx" });
  await rm(work, { recursive: true });
  console.log(texts[1].split("\n## ")[0]);
}
if (process.argv[1] === fileURLToPath(import.meta.url)) await main();
