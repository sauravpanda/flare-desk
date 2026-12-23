import { useState } from "react";
import {
  Check,
  Download,
  Pause,
  Play,
  RotateCw,
  ShieldCheck,
  Trash2,
  Wifi,
} from "lucide-react";
import {
  activate,
  enoughSpace,
  entryStatus,
  formatBytes,
  formatEta,
  fraction,
  isActiveModel,
  isLargeDownload,
  modelBytes,
  modelStore,
  networkHint,
  useModels,
  type ModelEntry,
} from "./models";
import { desk } from "./host/client";
import type { Settings } from "./types";

type Confirm = { id: string; kind: "delete" | "redownload" } | null;

/**
 * Settings' list of curated models: download, pick the active one, verify,
 * delete or download again. Changes apply right away, since they change files on disk.
 */
export default function ModelManager({
  settings,
  onActivated,
}: {
  /** Saved settings; the form's own copy may differ until saved. */
  settings: Settings;
  onActivated: (settings: Settings) => void;
}) {
  const { view, error, setError, refresh } = useModels();
  const [confirm, setConfirm] = useState<Confirm>(null);
  const [working, setWorking] = useState<string | null>(null);
  if (!modelStore) return null;

  async function act(id: string, run: () => Promise<unknown>) {
    setError("");
    setWorking(id);
    try {
      await run();
    } catch (e) {
      setError(String(e));
    } finally {
      setWorking(null);
      void refresh();
    }
  }
  async function remove(entry: ModelEntry, thenDownload: boolean) {
    setConfirm(null);
    await act(entry.id, async () => {
      if (isActiveModel(entry, settings)) {
        // The files are about to go; stop pointing at them first.
        const next = { ...settings, modelPath: null, tokenizerPath: null };
        await desk.saveSettings(next);
        onActivated(next);
      }
      await modelStore!.remove(entry.id);
      if (thenDownload) await modelStore!.download(entry.id);
    });
  }

  return (
    <section className="model-manager" aria-labelledby="model-manager-title">
      <h3 id="model-manager-title">Models</h3>
      {!view && !error && <p className="native-limits">Loading models…</p>}
      <ul>
        {view?.models.map((m) => {
          const status = entryStatus(m);
          const active = isActiveModel(m, settings);
          const busy = working === m.id;
          const p = m.download;
          return (
            <li key={m.id} className="model-row">
              <div className="model-row-head">
                <strong>{m.name}</strong>
                {m.label && <span className="model-label">{m.label}</span>}
                {active && status !== "damaged" && (
                  <span className="model-badge">
                    <Check size={12} /> In use
                  </span>
                )}
                <span className="model-size">{formatBytes(modelBytes(m))}</span>
              </div>
              <p className="model-summary">
                {m.summary}
                {m.tradeoff && (
                  <span className="model-tradeoff"> {m.tradeoff}</span>
                )}
              </p>
              {status === "available" && isLargeDownload(m) && view && (
                <p
                  className={`model-caution ${enoughSpace(m, view) ? "" : "error-text"}`}
                >
                  <Wifi size={12} aria-hidden="true" />
                  <span>
                    {enoughSpace(m, view)
                      ? networkHint(m)
                      : `Needs ${formatBytes(modelBytes(m))}, and only ${formatBytes(view.freeBytes ?? 0)} is free. Free up some space first.`}
                  </span>
                </p>
              )}
              {(status === "downloading" ||
                status === "verifying" ||
                status === "checking" ||
                status === "paused" ||
                status === "failed") &&
                p && (
                  <div className="model-progress">
                    <div
                      className="bar"
                      role="progressbar"
                      aria-label={`${m.name} ${status === "checking" ? "check" : "download"}`}
                      aria-valuemin={0}
                      aria-valuemax={100}
                      aria-valuenow={Math.floor(fraction(p) * 100)}
                    >
                      <span style={{ width: `${fraction(p) * 100}%` }} />
                    </div>
                    <small
                      className={status === "failed" ? "error-text" : undefined}
                    >
                      {status === "verifying" || status === "checking"
                        ? `Checking the ${status === "checking" ? "files" : "download"}…`
                        : status === "failed"
                          ? p.message
                          : `${formatBytes(p.received)} of ${formatBytes(p.total)}${
                              status === "paused"
                                ? ". Paused."
                                : p.bytesPerSec > 0
                                  ? `. ${formatEta(p.total - p.received, p.bytesPerSec)}.`
                                  : ""
                            }`}
                    </small>
                  </div>
                )}
              {status === "damaged" && (
                <p className="model-caution error-text" role="alert">
                  <span>{m.damaged!.message}</span>
                </p>
              )}
              {status === "installed" && p?.message && (
                <p className="model-caution" role="status">
                  <span>{p.message}</span>
                </p>
              )}
              {confirm?.id === m.id ? (
                <div
                  className="model-confirm"
                  role="group"
                  aria-label="Confirm"
                >
                  <span>
                    {confirm.kind === "delete"
                      ? `Delete ${m.name} from this device? You can download it again later.`
                      : `Download ${m.name} again? Flare deletes the copy on this device first.`}
                  </span>
                  <button
                    type="button"
                    className="danger"
                    onClick={() =>
                      void remove(m, confirm.kind === "redownload")
                    }
                  >
                    {confirm.kind === "delete" ? "Delete" : "Download again"}
                  </button>
                  <button type="button" onClick={() => setConfirm(null)}>
                    Keep it
                  </button>
                </div>
              ) : (
                <div className="model-actions">
                  {status === "installed" && !active && (
                    <button
                      type="button"
                      disabled={busy}
                      onClick={() =>
                        void act(m.id, async () =>
                          onActivated(await activate(m, settings)),
                        )
                      }
                    >
                      <Check size={14} /> {busy ? "Loading…" : "Use this model"}
                    </button>
                  )}
                  {status === "damaged" && (
                    <button
                      type="button"
                      disabled={busy}
                      onClick={() =>
                        void act(m.id, () => modelStore!.repair(m.id))
                      }
                    >
                      <RotateCw size={14} /> Download again
                    </button>
                  )}
                  {(status === "installed" || status === "damaged") && (
                    <>
                      <button
                        type="button"
                        disabled={busy}
                        aria-label={`Verify ${m.name}`}
                        onClick={() =>
                          void act(m.id, () => modelStore!.verify(m.id))
                        }
                      >
                        <ShieldCheck size={14} /> Verify
                      </button>
                      {status === "installed" && (
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() =>
                            setConfirm({ id: m.id, kind: "redownload" })
                          }
                        >
                          <RotateCw size={14} /> Download again
                        </button>
                      )}
                      <button
                        type="button"
                        disabled={busy}
                        aria-label={`Delete ${m.name}`}
                        onClick={() => setConfirm({ id: m.id, kind: "delete" })}
                      >
                        <Trash2 size={14} /> Delete
                      </button>
                    </>
                  )}
                  {status === "checking" && (
                    <button
                      type="button"
                      onClick={() =>
                        void act(m.id, () => modelStore!.stopVerify(m.id))
                      }
                    >
                      Stop checking
                    </button>
                  )}
                  {status === "available" && view && (
                    <button
                      type="button"
                      disabled={busy || !enoughSpace(m, view)}
                      onClick={() =>
                        void act(m.id, () => modelStore!.download(m.id))
                      }
                    >
                      <Download size={14} /> Download
                    </button>
                  )}
                  {status === "downloading" && (
                    <button
                      type="button"
                      onClick={() =>
                        void act(m.id, () => modelStore!.pause(m.id))
                      }
                    >
                      <Pause size={14} /> Pause
                    </button>
                  )}
                  {(status === "paused" || status === "failed") && (
                    <button
                      type="button"
                      disabled={busy}
                      onClick={() =>
                        void act(m.id, () => modelStore!.download(m.id))
                      }
                    >
                      <Play size={14} /> Resume
                    </button>
                  )}
                  {(status === "downloading" ||
                    status === "paused" ||
                    status === "failed") && (
                    <button
                      type="button"
                      onClick={() =>
                        void act(m.id, () => modelStore!.cancel(m.id))
                      }
                    >
                      Cancel download
                    </button>
                  )}
                </div>
              )}
            </li>
          );
        })}
      </ul>
      {view && view.freeBytes !== null && (
        <p className="native-limits">
          {formatBytes(view.freeBytes)} free on this device.
        </p>
      )}
      {error && (
        <p className="error-text" role="alert">
          {error}
        </p>
      )}
    </section>
  );
}
