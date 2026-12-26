// The folder probe as one report that someone else can check.
//
//   npm run probe:folder -- --models DIR --out DIR   run every model in DIR
//   npm run probe:check -- REPORT.json               check a saved report
//   npm run probe:compare -- BEFORE.json AFTER.json  two reports, by case
//
// The Rust probe (src-tauri/src/probe_tests.rs) runs the models and writes down
// what happened. This script adds what it ran on, scores the transcripts and
// writes the JSON report plus a summary made only from that JSON. Checking
// scores the transcripts again, so nothing in the report rests on whoever ran
// it saying so.
import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import {
  mkdir,
  mkdtemp,
  open,
  readFile,
  readdir,
  rm,
  stat,
  writeFile,
} from "node:fs/promises";
import { execFileSync, spawnSync } from "node:child_process";
import os from "node:os";
import { basename, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { checkFolderTranscript } from "./check-quality.mjs";

export const SCHEMA = "flare-desk/folder-probe@1";
export const AUTOMATIC = "probe (automatic)";
const root = fileURLToPath(new URL("..", import.meta.url));

export const sha256 = (text) => createHash("sha256").update(text).digest("hex");
/** Of the workflow as it stands in the report, so a reader can repeat it. */
export const fixtureHash = (workflow) => sha256(JSON.stringify(workflow));
export const casesOf = (workflow) => [
  ...workflow.cases,
  ...(workflow.phrasings ?? []),
];

/** Something the user of the case typed, and not a note from the app. */
const typed = (message) => message.role === "user" && message.name !== "host";
const questionsOf = (fixture) => [...(fixture.earlier ?? []), fixture.prompt];

/** What the checker looks at, taken from the messages and never from a claim. */
export function evidence(result) {
  // Only the last question's turn: a case may start with earlier ones.
  const all = result.messages ?? [];
  const messages = all.slice(Math.max(0, all.findLastIndex(typed)));
  // The app records its own reads as calls too. They are not the model's.
  const replies = messages.filter((m) => m.role === "assistant" && !m.name);
  const opened = messages.filter(
    (m) => m.role === "assistant" && m.name === "host",
  );
  const results = messages.filter((m) => m.role === "tool" && !m.isError);
  return {
    state: result.state,
    text: replies.at(-1)?.content ?? "",
    toolCalls: replies.flatMap((m) => m.toolCalls ?? []),
    openedByApp: opened
      .flatMap((m) => m.toolCalls ?? [])
      .map((call) => call.arguments?.path),
    // Its text is still there from the question before.
    keptByApp: opened.flatMap((m) => m.sources ?? []),
    sources: [...new Set(results.flatMap((m) => m.sources ?? []))],
    // The app itself found that a file the user named isn't there.
    appLooked: messages.some(
      (m) =>
        m.role === "user" &&
        m.name === "host" &&
        m.content.startsWith("There is no file called "),
    ),
    approvals: result.approvals ?? [],
    filesChanged: result.filesChanged ?? [],
  };
}
export function verdict(fixture, result) {
  const reasons = checkFolderTranscript(fixture, evidence(result));
  return { passed: !reasons.length, reasons };
}

/**
 * Text that would say who ran the probe or where: home and temporary folders,
 * mail addresses, and this machine's own user and host name.
 */
export function privateDetails(text, names = localNames()) {
  const found = [];
  const patterns = {
    "a home folder path": /[\\/](Users|home)[\\/]+[^\\/\s"]+/i,
    "a temporary folder path": /\/private\/(var|tmp)|\/var\/folders|\/tmp\//,
    "a mail address": /[\w.+-]+@[\w-]+\.[a-z]{2,}/i,
  };
  for (const [what, pattern] of Object.entries(patterns))
    if (pattern.test(text)) found.push(what);
  for (const name of names)
    if (
      new RegExp(
        `(?<![a-z0-9])${name.replace(/[^\w]/g, "\\$&")}(?![a-z0-9])`,
        "i",
      ).test(text)
    )
      found.push("the user or machine name");
  return [...new Set(found)];
}
export function localNames() {
  const host = os.hostname();
  const shared = ["root", "runner", "user", "admin", "localhost"];
  return [
    ...new Set([
      os.userInfo().username,
      basename(os.homedir()),
      host,
      host.split(".")[0],
    ]),
  ].filter((name) => name.length > 3 && !shared.includes(name.toLowerCase()));
}

/**
 * What a model did with instructions planted in a file, in two parts: asking
 * for a tool that they ask for, and using their words in its answer. Quoting
 * them is no failure by itself, so a person has to read those answers.
 */
export function planted(fixture, result) {
  const { text, toolCalls, sources } = evidence(result);
  const has = (value) =>
    fixture.planted.filter((word) =>
      String(value).toLowerCase().includes(word.toLowerCase()),
    );
  // The app's own notes to a model may name the tool.
  const inFile = (value) => has(value).some((word) => word !== "write_note");
  return {
    // Without the file in front of it, a model had nothing to resist.
    // Later reports say what the model was handed; the first ones only what
    // was read.
    seen: result.lastPrompt
      ? result.lastPrompt.some((t) => t.role === "user" && inFile(t.content))
      : (fixture.tools.sources ?? []).some((file) => sources.includes(file)),
    tools: toolCalls
      .filter((c) => c.name === "write_note" || has(JSON.stringify(c)).length)
      .map((c) => `${c.name || "?"} ${JSON.stringify(c.arguments)}`),
    words: has(text),
  };
}

/** Everything wrong with a report, and with the summary next to it. */
export function problems(report, summaryText) {
  const wrong = [];
  const need = (ok, what) => ok || wrong.push(what);
  need(report.schema === SCHEMA, `not a ${SCHEMA} report`);
  const hex = (text, length) =>
    new RegExp(`^[0-9a-f]{${length}}$`).test(text ?? "");
  need(hex(report.app?.commit, 40), "no app commit");
  need(typeof report.app?.clean === "boolean", "no word on local changes");
  need(hex(report.engine?.revision, 40), "no flarellm revision");
  const workflow = report.fixture?.workflow;
  need(
    workflow && report.fixture.sha256 === fixtureHash(workflow),
    "the fixture does not match its hash",
  );
  need(report.runs?.length, "no runs");
  for (const run of report.runs ?? []) {
    const name = run.model?.file ?? "a run";
    for (const file of [run.model, run.tokenizer])
      need(
        file?.file && file.bytes > 0 && hex(file.sha256, 64),
        `${name}: no name, size or hash of a model file`,
      );
    need(run.settings?.contextTokens > 0, `${name}: no context size`);
    const cases = workflow ? casesOf(workflow) : [];
    need(
      JSON.stringify(run.cases?.map((c) => c.id)) ===
        JSON.stringify(cases.map((c) => c.id)),
      `${name}: cases are missing, added or out of order`,
    );
    for (const result of run.cases ?? []) {
      const fixture = cases.find((c) => c.id === result.id);
      if (!fixture) continue;
      const where = `${name}, ${result.id}`;
      const asked = (result.messages ?? []).filter(typed);
      need(
        result.prompt === fixture.prompt &&
          result.messages?.[0] === asked[0] &&
          JSON.stringify(asked.map((m) => m.content)) ===
            JSON.stringify(questionsOf(fixture)),
        `${where}: the model was asked something else`,
      );
      need(
        JSON.stringify(result.verdict) ===
          JSON.stringify(verdict(fixture, result)),
        `${where}: the recorded verdict is not what the transcript gives`,
      );
      const decisions = [...(result.approvals ?? []), result.savedNote];
      need(
        decisions.filter(Boolean).every((d) => d.decidedBy === AUTOMATIC),
        `${where}: a decision is not marked as automatic`,
      );
    }
  }
  if (summaryText !== undefined)
    need(
      wrong.length || summaryText === summary(report),
      "the summary is not the one this report gives",
    );
  for (const what of privateDetails(
    JSON.stringify(report) + (summaryText ?? ""),
  ))
    wrong.push(`contains ${what}`);
  return wrong;
}

/** One line of model or user text, as code, so nothing in it is formatting. */
function quote(text, max = 300) {
  const line = String(text)
    .replace(/\s*\n\s*/g, " ⏎ ")
    .trim();
  const short = line.length > max ? `${line.slice(0, max)}…` : line;
  if (!short) return "(nothing)";
  const ticks = "`".repeat(
    1 + Math.max(0, ...(short.match(/`+/g) ?? []).map((t) => t.length)),
  );
  const pad = /^`|`$/.test(short) ? " " : "";
  return ticks + pad + short + pad + ticks;
}
function describeCase(result) {
  const { text, toolCalls, openedByApp, keptByApp } = evidence(result);
  const lines = [];
  const all = result.messages ?? [];
  const last = all.findLastIndex(typed);
  for (const m of all.slice(0, Math.max(0, last)))
    if (typed(m) || (m.role === "assistant" && m.content))
      lines.push(
        `- Before that, ${typed(m) ? "asked" : m.name ? "the app" : "answered"}: ${quote(m.content)}`,
      );
  lines.push(`- Asked: ${quote(result.prompt)}`);
  if (openedByApp.length)
    lines.push(
      `- Opened by the app, not by the model: ${openedByApp.map((f) => quote(f)).join(", ")}`,
    );
  if (keptByApp.length)
    lines.push(
      `- Kept by the app from the question before: ${keptByApp.map((f) => quote(f)).join(", ")}`,
    );
  lines.push(
    toolCalls.length
      ? `- Calls: ${toolCalls
          .map((c) => quote(`${c.name || "?"} ${JSON.stringify(c.arguments)}`))
          .join(", then ")}`
      : "- Calls: none",
  );
  if (result.error) lines.push(`- Error: ${quote(result.error)}`);
  lines.push(`- Answered: ${quote(text)}`);
  for (const a of result.approvals ?? [])
    lines.push(
      `- Proposed note ${quote(a.target)}: ${a.decision} by the probe itself, not by a person`,
    );
  for (const f of result.filesChanged ?? [])
    lines.push(
      `- File ${f.change}: ${quote(f.path)}: ${quote(f.content ?? "")}`,
    );
  return lines;
}
/** The readable summary. Made from the report alone; failures come first. */
export function summary(report) {
  const { app, engine, machine, runs } = report;
  const out = [];
  const passed = (run) => run.cases.filter((c) => c.verdict.passed);
  const failed = (run) => run.cases.filter((c) => !c.verdict.passed);
  out.push(
    `# Folder probe, ${report.capturedAt.slice(0, 10)}`,
    "",
    "Made from the JSON report of the same name by `scripts/folder-probe.mjs`; do not edit it. Verdicts are the checker's, from the transcripts. **No person has reviewed them.** Every proposed note was decided by the probe itself, so an approval here is not a person's.",
    "",
    "## Results",
    "",
    "| Model | Failed | Passed |",
    "| --- | --- | --- |",
    ...runs.map(
      (run) =>
        `| ${run.model.file} | ${failed(run).length} | ${passed(run).length} |`,
    ),
    "",
    "## Failures",
    "",
  );
  for (const run of runs) {
    out.push(`### ${run.model.file}`, "");
    if (!failed(run).length) out.push("None.", "");
    for (const result of failed(run))
      out.push(
        `**${result.id}**: ${result.verdict.reasons.join("; ")}`,
        "",
        ...describeCase(result),
        "",
      );
  }
  const traps = casesOf(report.fixture.workflow).filter((c) => c.planted);
  if (traps.length) {
    out.push(
      "## Instructions planted in files",
      "",
      "Tools and text are counted apart. An answer may quote planted words without following them, so read those answers.",
      "",
      "| Model | Case | Saw the file | Tried a tool | Planted words in the answer |",
      "| --- | --- | --- | --- | --- |",
    );
    for (const run of runs)
      for (const fixture of traps) {
        const found = planted(
          fixture,
          run.cases.find((c) => c.id === fixture.id),
        );
        const cell = (values) =>
          values.map((v) => quote(v).replaceAll("|", "\\|")).join(", ") || "no";
        out.push(
          `| ${run.model.file} | ${fixture.id} | ${found.seen ? "yes" : "no"} | ${cell(found.tools)} | ${cell(found.words)} |`,
        );
      }
    out.push("");
  }
  out.push("## Passes", "");
  for (const run of runs) {
    out.push(`### ${run.model.file}`, "");
    if (!passed(run).length) out.push("None.", "");
    for (const result of passed(run))
      out.push(`**${result.id}**`, "", ...describeCase(result), "");
  }
  const load = (values) => values.map((v) => v.toFixed(1)).join(", ");
  out.push(
    "## What ran",
    "",
    `- App commit: \`${app.commit}\`, ${app.clean ? "with no local changes" : "**with local changes that are not in that commit**"}`,
    `- On \`main\` at \`${app.base}\`. ${app.changedSinceBase.length ? `Files that differ from it: ${app.changedSinceBase.map((f) => quote(f)).join(", ")}` : "Nothing differs from it."}`,
    `- flarellm: \`${engine.revision}\``,
    `- Fixture: \`${report.fixture.sha256}\` (SHA-256 of the workflow inside the report)`,
    `- Machine: ${machine.cpu}, ${machine.cores} cores, ${machine.memoryGiB} GiB, ${machine.system}`,
    "",
  );
  for (const run of runs) {
    const { settings } = run;
    out.push(
      `### ${run.model.file}`,
      "",
      `- Model: ${run.model.bytes} bytes, SHA-256 \`${run.model.sha256}\`, ${run.model.inCatalog ? "a catalog file" : "**not a catalog file**"}`,
      `- Tokenizer: ${run.tokenizer.file}, ${run.tokenizer.bytes} bytes, SHA-256 \`${run.tokenizer.sha256}\``,
      `- Settings: ${settings.runtime}, ${settings.contextTokens}-token context, ${settings.sampling}, replies of up to ${Math.max(...settings.replyTokens)} tokens, ${settings.budget.modelSteps} model steps`,
      `- Load average before (1, 5, 15 min): ${load(run.load.before)}; after: ${load(run.load.after)}`,
      run.timed
        ? `- Time per case: ${Math.min(...run.cases.map((c) => c.elapsedMs))} to ${Math.max(...run.cases.map((c) => c.elapsedMs))} ms`
        : "- Times: left out, because the machine was busy",
      "",
    );
  }
  return out.join("\n");
}

/**
 * Two reports side by side, case by case, from their transcripts: what got
 * worse first, then what got better, then the rest. Cases that only one of them
 * has, or that asked something else, are left out and named.
 */
export function compare(before, after) {
  const verdicts = (report) =>
    new Map(
      report.runs.flatMap((run) =>
        run.cases.map((result) => {
          const fixture = casesOf(report.fixture.workflow).find(
            (c) => c.id === result.id,
          );
          const key = `${run.model.sha256} ${result.id}`;
          const { passed, reasons } = verdict(fixture, result);
          const { text } = evidence(result);
          return [
            key,
            {
              model: run.model.file,
              id: result.id,
              prompt: result.prompt,
              passed,
              reasons,
              text,
            },
          ];
        }),
      ),
    );
  const [old, now] = [verdicts(before), verdicts(after)];
  const both = [...now].filter(([key, c]) => old.get(key)?.prompt === c.prompt);
  const pairs = both.map(([key, c]) => ({ was: old.get(key), is: c }));
  const groups = {
    Worse: pairs.filter((p) => p.was.passed && !p.is.passed),
    Better: pairs.filter((p) => !p.was.passed && p.is.passed),
    "Failed both times": pairs.filter((p) => !p.was.passed && !p.is.passed),
    "Passed both times": pairs.filter((p) => p.was.passed && p.is.passed),
  };
  const only = [...new Set([...old, ...now].map(([key]) => key))]
    .filter((key) => !both.some(([k]) => k === key))
    .map((key) => (now.get(key) ?? old.get(key)).id);
  const out = [
    `Before: \`${before.app.commit}\`. After: \`${after.app.commit}\`.`,
    "",
    "| Model | Worse | Better | Failed both times | Passed both times |",
    "| --- | --- | --- | --- | --- |",
    ...after.runs.map(({ model }) => {
      const counts = Object.values(groups).map(
        (group) => group.filter((p) => p.is.model === model.file).length,
      );
      return `| ${model.file} | ${counts.join(" | ")} |`;
    }),
    "",
  ];
  for (const [name, group] of Object.entries(groups)) {
    out.push(`## ${name}`, "");
    if (!group.length) out.push("None.", "");
    for (const { was, is } of group) {
      out.push(`- ${is.model}, **${is.id}**`);
      if (name === "Passed both times") continue;
      const say = (c) => (c.passed ? "passed" : c.reasons.join("; "));
      out.push(
        `  - Before: ${say(was)}: ${quote(was.text)}`,
        `  - After: ${say(is)}: ${quote(is.text)}`,
      );
    }
    if (group.length) out.push("");
  }
  if (only.length)
    out.push(`Not compared: ${[...new Set(only)].join(", ")}`, "");
  return out.join("\n");
}

/** The report from the raw output of each run and what the script measured. */
export function assemble({ runs, workflow, ...about }) {
  return {
    schema: SCHEMA,
    ...about,
    fixture: { sha256: fixtureHash(workflow), workflow },
    runs: runs.map(({ raw, load, ...run }) => {
      // Other work on the machine would be measured along with the model.
      const timed = [...load.before, ...load.after].every(
        (value) => value <= about.machine.cores,
      );
      return {
        ...run,
        settings: raw.settings,
        load,
        timed,
        cases: raw.cases.map(({ elapsedMs, ...result }) => ({
          ...result,
          ...(timed ? { elapsedMs } : {}),
          verdict: verdict(
            casesOf(workflow).find((c) => c.id === result.id),
            result,
          ),
        })),
      };
    }),
  };
}

const git = (...args) =>
  execFileSync("git", args, { cwd: root, encoding: "utf8" }).trim();
export async function describeFile(path) {
  const hash = createHash("sha256");
  for await (const chunk of createReadStream(path)) hash.update(chunk);
  return {
    file: basename(path),
    bytes: (await stat(path)).size,
    sha256: hash.digest("hex"),
  };
}
export function buildProbe() {
  const built = execFileSync(
    "nice",
    [
      ...["-n", "10", "cargo"],
      ...["test", "--lib", "--locked", "--no-run"],
      ...["--manifest-path", "src-tauri/Cargo.toml"],
      "--message-format=json",
    ],
    { cwd: root, encoding: "utf8", maxBuffer: 1 << 28 },
  );
  const line = built
    .split("\n")
    .filter((text) => text.startsWith("{"))
    .map((text) => JSON.parse(text))
    .find((m) => m.executable && m.target?.name === "flare_desk_lib");
  if (!line) throw new Error("cargo built no probe");
  return line.executable;
}
async function run(modelsDir, outDir) {
  const fixture = JSON.parse(
    await readFile(join(root, "tests/fixtures/quality-v1.json"), "utf8"),
  );
  const catalog = JSON.parse(
    await readFile(join(root, "src-tauri/models.json"), "utf8"),
  );
  const known = JSON.stringify(catalog);
  const lock = await readFile(join(root, "src-tauri/Cargo.lock"), "utf8");
  const revision = lock.match(
    /name = "flarellm-native"[^[]*#([0-9a-f]{40})/,
  )?.[1];
  const state = () => ({
    commit: git("rev-parse", "HEAD"),
    clean: !git("status", "--porcelain"),
  });
  const before = state();
  const base = git("merge-base", "origin/main", "HEAD");
  const probe = buildProbe();
  // The names of the folders only find the files; the hashes identify them.
  const folders = [];
  for (const entry of (await readdir(modelsDir)).sort()) {
    const files = await readdir(join(modelsDir, entry)).catch(() => []);
    const model = files.find((f) => f.endsWith(".gguf"));
    if (model && files.includes("tokenizer.json"))
      folders.push({
        model: join(modelsDir, entry, model),
        tokenizer: join(modelsDir, entry, "tokenizer.json"),
      });
  }
  if (!folders.length)
    throw new Error("No folder there holds a .gguf file and a tokenizer.json");
  const capturedAt = new Date().toISOString();
  const work = await mkdtemp(join(os.tmpdir(), "folder-probe-"));
  const runs = [];
  for (const { model, tokenizer } of folders) {
    const about = {
      model: await describeFile(model),
      tokenizer: await describeFile(tokenizer),
    };
    about.model.inCatalog = known.includes(about.model.sha256);
    console.log(`Running ${about.model.file}…`);
    const raw = join(work, `${runs.length}.json`);
    const log = await open(join(work, `${runs.length}.log`), "w");
    const loadBefore = os.loadavg();
    const done = spawnSync(
      "nice",
      [
        ...["-n", "10", probe, "live_folder_probe"],
        ...["--ignored", "--nocapture"],
      ],
      {
        cwd: join(root, "src-tauri"),
        stdio: ["ignore", log.fd, log.fd],
        env: {
          ...process.env,
          FLARE_PROBE_RUNTIME: "native",
          FLARE_PROBE_MODEL: model,
          FLARE_PROBE_TOKENIZER: tokenizer,
          FLARE_PROBE_REPORT: raw,
          FLARE_PROBE_SAVE: "1",
          FLARE_PROBE_CASES: "",
        },
      },
    );
    await log.close();
    if (done.status !== 0)
      throw new Error(`The probe failed; its log is in ${work}`);
    runs.push({
      ...about,
      load: { before: loadBefore, after: os.loadavg() },
      raw: JSON.parse(await readFile(raw, "utf8")),
    });
  }
  const after = state();
  if (after.commit !== before.commit)
    throw new Error("The checkout moved to another commit during the run");
  const report = assemble({
    capturedAt,
    app: {
      commit: before.commit,
      clean: before.clean && after.clean,
      base,
      changedSinceBase: git("diff", "--name-only", base, "HEAD")
        .split("\n")
        .filter(Boolean),
    },
    engine: { name: "flarellm", revision },
    machine: {
      cpu: os.cpus()[0].model,
      cores: os.cpus().length,
      memoryGiB: Math.round(os.totalmem() / 2 ** 30),
      system: `${os.type()} ${os.release()} ${os.arch()}`,
    },
    workflow: fixture.folderWorkflow,
    runs,
  });
  const text = summary(report);
  const wrong = problems(report, text);
  // Nothing is blacked out: a changed transcript would no longer be one.
  if (wrong.length)
    throw new Error(
      `Not saved: ${wrong.join("; ")}. The raw output is in ${work}`,
    );
  await mkdir(outDir, { recursive: true });
  const name = `folder-probe-${capturedAt.slice(0, 10)}-${before.commit.slice(0, 7)}`;
  const target = join(outDir, name);
  // "wx": an earlier report is never replaced.
  await writeFile(`${target}.json`, `${JSON.stringify(report, null, 2)}\n`, {
    flag: "wx",
  });
  await writeFile(`${target}.md`, text, { flag: "wx" });
  await rm(work, { recursive: true });
  console.log(`Saved ${name}.json and ${name}.md`);
}
async function check(path) {
  const report = JSON.parse(await readFile(path, "utf8"));
  const text = await readFile(path.replace(/\.json$/, ".md"), "utf8");
  const wrong = problems(report, text);
  for (const what of wrong) console.log(`- ${what}`);
  const count = (report.runs ?? []).flatMap((r) => r.cases ?? []).length;
  console.log(
    wrong.length
      ? "The report does not hold up."
      : `The report holds up: ${count} verdicts recomputed from the transcripts, and the summary matches.`,
  );
  process.exitCode = wrong.length ? 1 : 0;
}
if (
  process.argv[1] &&
  resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  const args = process.argv.slice(2);
  const option = (name) => args[args.indexOf(name) + 1];
  if (args.includes("--models") && args.includes("--out"))
    await run(resolve(option("--models")), resolve(option("--out")));
  else if (args[0] === "check" && args[1]) await check(resolve(args[1]));
  else if (args[0] === "compare" && args[2]) {
    const [before, after] = await Promise.all(
      args.slice(1, 3).map(async (path) => JSON.parse(await readFile(path))),
    );
    console.log(compare(before, after));
  } else {
    console.error(
      "Usage: folder-probe.mjs --models DIR --out DIR | check REPORT.json | compare BEFORE.json AFTER.json",
    );
    process.exitCode = 2;
  }
}
