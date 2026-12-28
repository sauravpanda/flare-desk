import { useState } from "react";
import { Download, Upload } from "lucide-react";
import { desk, historyFiles, type ImportReport } from "./host/client";

const count = (n: number, one: string, many = `${one}s`) =>
  `${n} ${n === 1 ? one : many}`;

/** Says what an import did, including everything it left out. */
export function describeImport(report: ImportReport): string {
  const parts = [
    report.added
      ? `Added ${count(report.added, "conversation")}.`
      : "Nothing new to add.",
  ];
  if (report.unchanged)
    parts.push(
      `${count(report.unchanged, "conversation was", "conversations were")} already here.`,
    );
  if (report.kept)
    parts.push(
      `${count(report.kept, "conversation differs", "conversations differ")} from the file; the version here was kept.`,
    );
  if (report.deleted)
    parts.push(
      `${count(report.deleted, "conversation")} you deleted here ${report.deleted === 1 ? "was" : "were"} not restored.`,
    );
  if (report.interrupted)
    parts.push(
      `${count(report.interrupted, "unfinished task was", "unfinished tasks were")} stopped; retry to start again.`,
    );
  return parts.join(" ");
}

/** Shows the whole report before anything is saved; nothing is ever sent. */
function Diagnostics() {
  const [report, setReport] = useState("");
  const [saved, setSaved] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  async function run(action: () => Promise<void>) {
    setSaved(false);
    setError("");
    try {
      await action();
    } catch (e) {
      setError(String(e));
    }
  }
  const prepare = () =>
    run(async () => setReport(await historyFiles!.diagnostics()));
  return (
    <details
      className="diagnostics"
      onToggle={(e) => {
        if (e.currentTarget.open) void prepare();
      }}
    >
      <summary>Diagnostic report</summary>
      <p>
        For reporting a problem. This is everything the file will contain. It
        has no messages, file names, folders, addresses or model file names.
        Flare Desk never sends it anywhere.
      </p>
      {report && (
        <>
          <pre tabIndex={0} aria-label="Diagnostic report contents">
            {report}
          </pre>
          <button
            type="button"
            disabled={saving}
            onClick={() => {
              setSaving(true);
              void run(async () =>
                setSaved(await historyFiles!.saveDiagnostics(report)),
              ).finally(() => setSaving(false));
            }}
          >
            <Download size={14} aria-hidden="true" /> Save this report…
          </button>
        </>
      )}
      <p role="status">{saved ? "The report was saved." : ""}</p>
      {error && (
        <p className="error-text" role="alert">
          {error}
        </p>
      )}
    </details>
  );
}

/** Settings' export and import of the history. Desktop app only. */
export default function YourData() {
  const [working, setWorking] = useState<"export" | "import" | null>(null);
  const [result, setResult] = useState("");
  const [error, setError] = useState("");
  async function run(kind: "export" | "import") {
    setWorking(kind);
    setResult("");
    setError("");
    try {
      if (kind === "export") {
        if (await historyFiles!.export()) setResult("Your history was saved.");
      } else {
        const report = await historyFiles!.import();
        if (report) setResult(describeImport(report));
        await desk.refresh();
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setWorking(null);
    }
  }
  return (
    <section className="your-data" aria-labelledby="your-data-title">
      <h3 id="your-data-title">Your data</h3>
      <p>
        An export holds your conversations, with attachments and file excerpts,
        and isn’t encrypted. Shared folders, settings and models are left out.
        Importing adds what’s missing and never replaces what’s here.
      </p>
      <div className="your-data-actions">
        <button
          type="button"
          disabled={working !== null}
          onClick={() => void run("export")}
        >
          <Download size={14} aria-hidden="true" />
          {working === "export" ? "Exporting…" : "Export…"}
        </button>
        <button
          type="button"
          disabled={working !== null}
          onClick={() => void run("import")}
        >
          <Upload size={14} aria-hidden="true" />
          {working === "import" ? "Importing…" : "Import…"}
        </button>
      </div>
      <p role="status">{result}</p>
      {error && (
        <p className="error-text" role="alert">
          {error}
        </p>
      )}
      <Diagnostics />
    </section>
  );
}
