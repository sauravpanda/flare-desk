// Measures the on-device model on a connected iPhone at several context
// lengths, with a debug build of the app (src-tauri/src/context_check.rs).
//
//   npm run probe:context -- --device UDID [--app ID] [--contexts 512,2048]
//                            [--models CATALOG_ID,...] [--out DIR]
//
// The app is started once and ends itself. It uses made-up text and leaves its
// conversations alone. docs/on-device-models.md has the steps.
import { spawn, execFileSync } from "node:child_process";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const LIMIT_MS = 25 * 60 * 1000;

/** The steps of a run. The last one may be cut off, if iOS ended the app. */
export function linesOf(text) {
  return text.split("\n").flatMap((line) => {
    try {
      return [JSON.parse(line)];
    } catch {
      return [];
    }
  });
}

const mib = (bytes) =>
  bytes == null ? "–" : Math.round(bytes / 2 ** 20).toLocaleString("en-US");
const seconds = (ms) => (ms / 1000).toFixed(2);

/** The steps of each model and length, which begin with loading it. */
function measured(lines) {
  const runs = [];
  for (const line of lines) {
    if (line.step === "loaded") runs.push([]);
    if (line.step !== "phone") runs.at(-1)?.push(line);
  }
  return runs;
}
const PAUSE_MS = 1000;
/** A row for each prompt. Unfinished or paused runs are never measurements. */
function rowsOf([loaded, ...steps]) {
  const stops = steps.filter((l) => l.step === "stopped");
  const start = `${loaded.model} | ${loaded.context.toLocaleString("en-US")}`;
  if (stops.length < 2) return [`| ${start} | not finished | | | | | |`];
  if (steps.some((s) => s.memory?.longestGapMs > PAUSE_MS))
    return [`| ${start} | iOS suspended the app | | | | | |`];
  return ["short", "full"].map((prompt) => {
    const rounds = steps.filter(
      (l) => l.step === "answered" && l.prompt === prompt,
    );
    const last = rounds.at(-1);
    const slowest = stops.map((s) =>
      s.missed === s.tries ? "–" : `${Math.round(s.slowestMs)}`,
    );
    const left = Math.min(...rounds.map((r) => r.memory.leastLeft ?? Infinity));
    return `| ${[
      start,
      `${prompt}, ${last.promptTokens.toLocaleString("en-US")}`,
      mib(Math.max(...rounds.map((r) => r.memory.highest))),
      mib(Number.isFinite(left) ? left : null),
      rounds.map((r) => seconds(r.firstTextMs)).join(" / "),
      last.replySpeed?.toFixed(0) ?? "–",
      prompt === "full" ? slowest.join(" / ") : "",
    ].join(" | ")} |`;
  });
}
export function summary(lines) {
  const phones = lines.filter((l) => l.step === "phone");
  const seen = (key) => [...new Set(phones.map((p) => p[key]))].join(", ");
  const end = lines.at(-1);
  return [
    "| Model | Context | Prompt, tokens | Highest footprint, MiB | Least left, MiB | First text, s (first / second time) | Tokens per second | Slowest stop, ms (reading / writing) |",
    "| --- | --- | --- | --- | --- | --- | --- | --- |",
    ...measured(lines).flatMap(rowsOf),
    "",
    `Heat: ${seen("heat")}. Battery: ${seen("battery")}. Low Power Mode: ${seen("lowPower")}. Memory of the phone, MiB: ${mib(phones[0]?.physicalMemory)}.`,
    end?.step === "done"
      ? ""
      : `\n**The check did not finish:** ${end?.error ?? "the app ended first"}.`,
  ].join("\n");
}

function locked(device) {
  const args = ["devicectl", "device", "info", "lockState", "--device", device];
  const said = execFileSync("xcrun", args, { encoding: "utf8" });
  return !/passcodeRequired: false/.test(said);
}
function measure({ device, app, models, contexts }) {
  const run = String(Date.now());
  const env = {
    FLARE_DESK_CONTEXT_CHECK: contexts,
    FLARE_DESK_CONTEXT_CHECK_RUN: run,
  };
  if (models) env.FLARE_DESK_CONTEXT_CHECK_MODELS = models;
  const args = ["devicectl", "device", "process", "launch"];
  args.push("--device", device, "--terminate-existing", "--console");
  args.push("--environment-variables", JSON.stringify(env), app);
  return new Promise((done, fail) => {
    // Attached to the console only to notice when the app ends.
    const child = spawn("xcrun", args, { stdio: ["ignore", "pipe", "pipe"] });
    let output = "";
    child.stdout.on("data", (data) => (output += data));
    child.stderr.on("data", (data) => (output += data));
    const timer = setTimeout(() => child.kill(), LIMIT_MS);
    child.on("error", fail);
    child.on("close", () => {
      clearTimeout(timer);
      fetchLines(device, app, run).then(done, () =>
        fail(new Error(`The app wrote no results.\n${output}`)),
      );
    });
  });
}
/** What the run wrote to the app's temporary folder. */
async function fetchLines(device, app, run) {
  const dir = await mkdtemp(join(tmpdir(), "phone-context-"));
  try {
    const args = ["devicectl", "device", "copy", "from", "--device", device];
    args.push("--domain-type", "appDataContainer", "--domain-identifier", app);
    args.push("--source", `tmp/context-check-${run}.txt`);
    args.push("--destination", join(dir, "run.txt"));
    execFileSync("xcrun", args, { stdio: "pipe", timeout: 60_000 });
    return linesOf(await readFile(join(dir, "run.txt"), "utf8"));
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}

async function main(args) {
  const option = (name, usual) => {
    const at = args.indexOf(`--${name}`);
    return at < 0 ? usual : args[at + 1];
  };
  const device = option("device");
  if (!device) throw new Error("Say which phone: --device UDID");
  // A copy for tests, so that nobody's own app is stopped.
  const app = option("app", "com.flarellm.desk.test");
  if (locked(device)) throw new Error("The phone is locked. Unlock it first.");
  const contexts = option("contexts", "512,1024,1536,2048");
  const models = option("models");
  const lines = await measure({ device, app, models, contexts });
  const text = summary(lines);
  const out = option("out");
  if (out) {
    await mkdir(out, { recursive: true });
    await writeFile(
      join(out, "phone-context.json"),
      JSON.stringify(lines, null, 2),
    );
    await writeFile(join(out, "phone-context.md"), text);
  }
  console.log(text);
}
if (
  process.argv[1] &&
  resolve(process.argv[1]) === fileURLToPath(import.meta.url)
)
  main(process.argv.slice(2)).catch((error) => {
    console.error(error.message);
    process.exitCode = 1;
  });
