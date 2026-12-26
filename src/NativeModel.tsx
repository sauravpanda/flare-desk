import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { FileCheck2, FileUp } from "lucide-react";
import { nativeModels, type ModelInfo } from "./host/client";
import type { Settings } from "./types";

/** Mirrors the engine's allow-list (flare-native `NativeEngine::load`). */
export const nativeLimits =
  "Preview: dense Qwen3 models up to 1.7B parameters with Q8_0, Q4_K_M, Q4_0 or F32 weights, plus the model’s tokenizer.json. The conversation and the reply share a context of 2,048 tokens on a computer or 512 on a phone.";

// iOS and Android have no file type for .gguf, so filtering would hide it.
export const mobileOS = /iPhone|iPad|iPod|Android/i.test(navigator.userAgent);

export function fileName(path: string | null | undefined) {
  return path?.split(/[\\/]/).pop() ?? "";
}

export function describeModel(info: ModelInfo) {
  const size =
    info.bytes >= 1e9
      ? `${(info.bytes / 1e9).toFixed(1)} GB`
      : `${Math.max(0.1, info.bytes / 1e6).toFixed(1)} MB`;
  const threads = info.threads ? ` · ${info.threads} threads` : "";
  return `Ready: ${info.name} · ${size} · ${info.contextTokens}-token context${threads}`;
}

export type ModelState = "idle" | "busy" | "ready" | "error";
type Status = { kind: ModelState; text: string };

/**
 * Picks a local GGUF model and tokenizer for the on-device runtime and loads
 * them right away, so a bad choice is reported here instead of mid-chat.
 */
export default function NativeModelFields({
  form,
  onChange,
  onState,
}: {
  form: Settings;
  onChange: (paths: Pick<Settings, "modelPath" | "tokenizerPath">) => void;
  /** Lets the dialog hold Save while loading or after a rejected model. */
  onState: (state: ModelState) => void;
}) {
  const [status, setStatus] = useState<Status>({ kind: "idle", text: "" });
  const busy = status.kind === "busy";
  useEffect(() => onState(status.kind), [status.kind, onState]);

  async function check(modelPath: string, tokenizerPath: string) {
    if (!nativeModels) return;
    setStatus({ kind: "busy", text: "Loading the model…" });
    try {
      const info = await nativeModels.check(modelPath, tokenizerPath);
      setStatus({ kind: "ready", text: describeModel(info) });
    } catch (error) {
      setStatus({ kind: "error", text: String(error) });
    }
  }

  async function choose(which: "modelPath" | "tokenizerPath") {
    if (!nativeModels) return;
    const picked = await open({
      multiple: false,
      directory: false,
      title:
        which === "modelPath" ? "Choose a GGUF model" : "Choose tokenizer.json",
      filters: mobileOS
        ? undefined
        : [
            which === "modelPath"
              ? { name: "GGUF model", extensions: ["gguf"] }
              : { name: "Tokenizer", extensions: ["json"] },
          ],
    });
    if (typeof picked !== "string") return;
    setStatus({
      kind: "busy",
      text: mobileOS ? "Importing into Flare Desk…" : "Opening…",
    });
    try {
      const path = await nativeModels.useFile(picked);
      const next = {
        modelPath: form.modelPath ?? null,
        tokenizerPath: form.tokenizerPath ?? null,
        [which]: path,
      };
      onChange(next);
      if (next.modelPath && next.tokenizerPath)
        await check(next.modelPath, next.tokenizerPath);
      else setStatus({ kind: "idle", text: "" });
    } catch (error) {
      setStatus({ kind: "error", text: String(error) });
    }
  }

  return (
    <div className="native-model">
      <div className="file-field">
        <span id="model-file-label">Model (.gguf)</span>
        <button
          type="button"
          aria-describedby="model-file-label"
          onClick={() => void choose("modelPath")}
          disabled={busy}
        >
          <FileUp size={15} />
          {fileName(form.modelPath) || "Choose a model file"}
        </button>
      </div>
      <div className="file-field">
        <span id="tokenizer-file-label">Tokenizer (tokenizer.json)</span>
        <button
          type="button"
          aria-describedby="tokenizer-file-label"
          onClick={() => void choose("tokenizerPath")}
          disabled={busy}
        >
          <FileUp size={15} />
          {fileName(form.tokenizerPath) || "Choose tokenizer.json"}
        </button>
      </div>
      <div className="connection-test">
        <button
          type="button"
          onClick={() => void check(form.modelPath!, form.tokenizerPath!)}
          disabled={busy || !form.modelPath || !form.tokenizerPath}
        >
          <FileCheck2 size={13} /> {busy ? "Working…" : "Check model"}
        </button>
        <span
          role="status"
          className={status.kind === "error" ? "error-text" : undefined}
        >
          {status.text}
        </span>
      </div>
      {/* Engine errors about the model already state these limits. */}
      {status.kind !== "error" && (
        <p className="native-limits">{nativeLimits}</p>
      )}
    </div>
  );
}
