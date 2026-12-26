import { useCallback, useEffect, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { desk, nativeModels } from "./host/client";
import type { Settings } from "./types";

/** Mirrors `models::DownloadState` in src-tauri. */
export type DownloadState =
  | "downloading"
  | "verifying"
  | "paused"
  | "installed"
  | "failed"
  | "cancelled"
  | "checking"
  | "damaged";
export type Progress = {
  id: string;
  state: DownloadState;
  received: number;
  total: number;
  bytesPerSec: number;
  message: string | null;
};
type CatalogFile = { file: string; url: string; bytes: number; sha256: string };
/** One curated model from src-tauri/models.json. */
export type CatalogModel = {
  id: string;
  name: string;
  /** One word that sets the choices apart, such as "Fast" or "Better". */
  label?: string;
  summary: string;
  /** What this choice gains or costs next to the others. */
  tradeoff?: string;
  goodFor: string[];
  recommended: boolean;
  engine: { architecture: string; parameters: number; quantization: string };
  model: CatalogFile;
  tokenizer: CatalogFile;
};
export type ModelEntry = CatalogModel & {
  installed: { model: string; tokenizer: string } | null;
  /** The files on disk don't match the catalog, so Flare won't load them. */
  damaged?: {
    message: string;
    paths: { model: string; tokenizer: string };
  } | null;
  download: Progress | null;
};
export type ModelsView = { models: ModelEntry[]; freeBytes: number | null };

/** Catalog downloads run in the app's Rust host; the browser panel has none. */
export const modelStore =
  isTauri() && nativeModels
    ? {
        list: () => invoke<ModelsView>("desk_models"),
        download: (id: string) => invoke<void>("desk_download_model", { id }),
        pause: (id: string) => invoke<void>("desk_pause_download", { id }),
        cancel: (id: string) => invoke<void>("desk_cancel_download", { id }),
        remove: (id: string) => invoke<void>("desk_delete_model", { id }),
        /** Checks an installed model's files; the result arrives as progress. */
        verify: (id: string) => invoke<void>("desk_verify_model", { id }),
        stopVerify: (id: string) => invoke<void>("desk_stop_verify", { id }),
        /** Replaces a damaged model's bad files. */
        repair: (id: string) => invoke<void>("desk_repair_model", { id }),
        onProgress: (fn: (progress: Progress) => void) =>
          listen<Progress>("model-download", (event) => fn(event.payload)),
      }
    : null;

export const modelBytes = (m: CatalogModel) =>
  m.model.bytes + m.tokenizer.bytes;

/** Downloads at or above this size get a stronger Wi-Fi and storage note. */
export const LARGE_DOWNLOAD_BYTES = 1e9;

export const isLargeDownload = (m: CatalogModel) =>
  modelBytes(m) >= LARGE_DOWNLOAD_BYTES;

/** The Wi-Fi advice for downloading `m`, scaled to its size. */
export function networkHint(m: CatalogModel) {
  return isLargeDownload(m)
    ? `${formatBytes(modelBytes(m))} is a big download. Use Wi-Fi: on mobile data it can take a long time and use much of your plan.`
    : "A large download. Use Wi-Fi if your data plan is limited.";
}

/** Decimal units, as iOS and macOS report storage. */
export function formatBytes(bytes: number) {
  if (bytes >= 1e9) return `${(bytes / 1e9).toFixed(1)} GB`;
  return `${Math.round(bytes / 1e6)} MB`;
}

export function formatEta(remaining: number, bytesPerSec: number) {
  if (!(bytesPerSec > 0) || remaining <= 0) return "";
  const seconds = remaining / bytesPerSec;
  if (seconds < 60) return "Less than a minute left";
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `About ${minutes} min left`;
  const hours = Math.floor(minutes / 60);
  return `About ${hours} h ${minutes % 60} min left`;
}

export function fraction(progress: Pick<Progress, "received" | "total">) {
  return progress.total > 0
    ? Math.min(1, Math.max(0, progress.received / progress.total))
    : 0;
}

export type EntryStatus =
  | "available"
  | "downloading"
  | "verifying"
  | "paused"
  | "failed"
  | "installed"
  | "checking"
  | "damaged";
/** What a catalog entry's row or card should show. */
export function entryStatus(entry: ModelEntry): EntryStatus {
  // Work under way wins over what the last listing said about the files.
  switch (entry.download?.state) {
    case "checking":
    case "downloading":
    case "verifying":
      return entry.download.state;
  }
  if (entry.damaged) return "damaged";
  if (entry.installed) return "installed";
  switch (entry.download?.state) {
    case "paused":
    case "failed":
      return entry.download.state;
    default:
      return "available";
  }
}

export function enoughSpace(entry: CatalogModel, view: ModelsView) {
  // Unknown free space should not block; the host checks again before starting.
  return view.freeBytes === null || view.freeBytes >= modelBytes(entry);
}

export function isActiveModel(entry: ModelEntry, settings: Settings) {
  const path = entry.installed?.model ?? entry.damaged?.paths.model;
  return !!path && settings.runtime === "native" && settings.modelPath === path;
}

/** The name of the listed model whose file this is; none for the user's own. */
export async function catalogName(path: string | null | undefined) {
  if (!path) return;
  const view = await modelStore?.list().catch(() => undefined);
  return view?.models.find(
    (m) => (m.installed?.model ?? m.damaged?.paths.model) === path,
  )?.name;
}

/** Bytes already here from a download that stopped, or 0. */
export function partlyDownloaded(entry: ModelEntry) {
  return ["paused", "failed"].includes(entryStatus(entry))
    ? (entry.download?.received ?? 0)
    : 0;
}

/** Loads an installed model into the engine, then makes it the one Flare uses. */
export async function activate(entry: ModelEntry, settings: Settings) {
  if (!entry.installed || !nativeModels)
    throw new Error("Download the model first.");
  await nativeModels.check(entry.installed.model, entry.installed.tokenizer);
  const next: Settings = {
    ...settings,
    runtime: "native",
    model: entry.name,
    modelPath: entry.installed.model,
    tokenizerPath: entry.installed.tokenizer,
  };
  await desk.saveSettings(next);
  return next;
}

/** The catalog view, kept current by the host's progress events. */
export function useModels() {
  const [view, setView] = useState<ModelsView | null>(null);
  const [error, setError] = useState("");
  const refresh = useCallback(async () => {
    if (!modelStore) return;
    try {
      setView(await modelStore.list());
    } catch (e) {
      setError(String(e));
    }
  }, []);
  useEffect(() => {
    if (!modelStore) return;
    let active = true;
    void refresh();
    const unlisten = modelStore.onProgress((progress) => {
      if (!active) return;
      setView(
        (v) =>
          v && {
            ...v,
            models: v.models.map((m) =>
              m.id === progress.id ? { ...m, download: progress } : m,
            ),
          },
      );
      // A finished, failed or stopped download changes files on disk.
      if (!["downloading", "verifying", "checking"].includes(progress.state))
        void refresh();
    });
    return () => {
      active = false;
      void unlisten.then((stop) => stop()).catch(() => undefined);
    };
  }, [refresh]);
  return { view, error, setError, refresh };
}
