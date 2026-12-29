import { invoke, isTauri } from "@tauri-apps/api/core";
import { BrowserHost } from "./browser";
import { FlareHttpRuntime } from "./runtime";
import {
  type ActionCheck,
  type Capabilities,
  isActive,
  type DeskHost,
  type Grant,
  type NoteDraft,
  type ReviewOutcome,
  type SaveNote,
  type Snapshot,
  type Submit,
  type Task,
} from "./contract";
import type { Settings } from "../types";
import { storageKey } from "../storage";
import { isMobileDevice } from "../phone";
/**
 * Folder tools need the native host and a folder picker. The browser panel has
 * no filesystem, and the dialog plugin cannot pick folders on iOS or Android.
 */
export const desktopTools = isTauri() && !isMobileDevice(navigator);
class NativeHost implements DeskHost {
  initialize() {
    return invoke<Snapshot>("desk_initialize", {
      legacy: localStorage.getItem(storageKey),
    });
  }
  snapshot() {
    return invoke<Snapshot>("desk_snapshot");
  }
  capabilities() {
    return invoke<Capabilities>("desk_capabilities");
  }
  submit(input: Submit) {
    return invoke<Task>("desk_submit", { input });
  }
  cancel(taskId: string) {
    return invoke<void>("desk_cancel", { taskId });
  }
  saveSettings(settings: Settings) {
    return invoke<void>("desk_settings", { settings });
  }
  async deleteConversation(conversationId: string) {
    localStorage.removeItem(storageKey);
    return invoke<boolean>("desk_delete", { conversationId });
  }
  shareFolder() {
    return invoke<Grant | null>("desk_share_folder");
  }
  revokeGrant(grantId: string) {
    return invoke<void>("desk_revoke_grant", { grantId });
  }
  approve(approvalId: string) {
    return invoke<void>("desk_approve", { approvalId });
  }
  deny(approvalId: string) {
    return invoke<void>("desk_deny", { approvalId });
  }
  checkAction(taskId: string) {
    return invoke<ActionCheck>("desk_check_action", { taskId });
  }
  settleAction(taskId: string, outcome: ReviewOutcome) {
    return invoke<void>("desk_settle_action", { taskId, outcome });
  }
  noteDraft(conversationId: string, messageId: string, grantId: string) {
    return invoke<NoteDraft>("desk_note_draft", {
      conversationId,
      messageId,
      grantId,
    });
  }
  saveNote(input: SaveNote) {
    return invoke<Task>("desk_save_note", { input });
  }
}
// Module-owned service: React only subscribes. Native workers continue through
// webview reloads; panel workers stop on document unload and recover explicitly.
class Client {
  private host!: DeskHost;
  private listeners = new Set<() => void>();
  private state: { snapshot: Snapshot | null; error: string } = {
    snapshot: null,
    error: "",
  };
  private refreshing = false;
  constructor() {
    void this.initialize().catch((error) => this.publish(null, String(error)));
  }
  private async initialize() {
    if (!isTauri()) {
      if (!navigator.locks)
        throw new Error(
          "Exclusive task ownership requires a browser with Web Locks support.",
        );
      // Keep one document authoritative until unload. Never recover another
      // still-running panel's tasks as though its host had crashed.
      await new Promise<void>((resolve, reject) => {
        void navigator.locks
          .request("flare-desk-host-v1", { ifAvailable: true }, (lock) => {
            if (!lock) {
              reject(
                new Error(
                  "Another Flare Desk panel owns this storage. Close it and reload this panel.",
                ),
              );
              return;
            }
            resolve();
            return new Promise<void>(() => {});
          })
          .catch(reject);
      });
    }
    this.host = isTauri()
      ? new NativeHost()
      : new BrowserHost(localStorage, new FlareHttpRuntime());
    this.publish(await this.host.initialize(), "");
    setInterval(() => void this.refresh(), 150);
    if (!isTauri())
      window.addEventListener("pagehide", () => {
        const task = this.state.snapshot?.tasks.find(isActive);
        if (task)
          void this.perform(() => this.host.cancel(task.id)).catch(
            () => undefined,
          );
      });
  }
  subscribe = (fn: () => void) => {
    this.listeners.add(fn);
    return () => {
      this.listeners.delete(fn);
    };
  };
  getState = () => this.state;
  /** Asked again after settings change: the model decides what tools fit. */
  capabilities() {
    return this.host.capabilities();
  }
  private publish(snapshot: Snapshot | null, error: string) {
    if (JSON.stringify(this.state) === JSON.stringify({ snapshot, error }))
      return;
    this.state = { snapshot, error };
    this.listeners.forEach((fn) => fn());
  }
  async refresh() {
    if (this.refreshing) return;
    this.refreshing = true;
    try {
      this.publish(await this.host.snapshot(), "");
    } catch (error) {
      this.publish(this.state.snapshot, String(error));
    } finally {
      this.refreshing = false;
    }
  }
  async perform<T>(operation: () => Promise<T>): Promise<T> {
    try {
      const result = await operation();
      await this.refresh();
      return result;
    } catch (error) {
      this.publish(this.state.snapshot, String(error));
      throw error;
    }
  }
  submit(input: Submit) {
    return this.perform(() => this.host.submit(input));
  }
  cancel(id: string) {
    return this.perform(() => this.host.cancel(id));
  }
  saveSettings(settings: Settings) {
    return this.perform(() => this.host.saveSettings(settings));
  }
  deleteConversation(id: string) {
    return this.perform(() => this.host.deleteConversation(id));
  }
  shareFolder() {
    return this.perform(() => this.host.shareFolder());
  }
  revokeGrant(id: string) {
    return this.perform(() => this.host.revokeGrant(id));
  }
  approve(id: string) {
    return this.perform(() => this.host.approve(id));
  }
  deny(id: string) {
    return this.perform(() => this.host.deny(id));
  }
  checkAction(taskId: string) {
    return this.host.checkAction(taskId);
  }
  settleAction(taskId: string, outcome: ReviewOutcome) {
    return this.perform(() => this.host.settleAction(taskId, outcome));
  }
  noteDraft(conversationId: string, messageId: string, grantId: string) {
    return this.host.noteDraft(conversationId, messageId, grantId);
  }
  saveNote(input: SaveNote) {
    return this.perform(() => this.host.saveNote(input));
  }
}
export const desk = new Client();

/** What an import did, counted in conversations (and unfinished tasks). */
export type ImportReport = {
  added: number;
  unchanged: number;
  kept: number;
  deleted: number;
  interrupted: number;
};
/**
 * Export and import of the history, and diagnostics. The host opens the file dialogs, so the
 * page never names a path. The result is false or null when cancelled.
 */
export const historyFiles = desktopTools
  ? {
      export: () => invoke<boolean>("desk_export"),
      import: () => invoke<ImportReport | null>("desk_import"),
      /** The diagnostic report, exactly as it would be saved. */
      diagnostics: () => invoke<string>("desk_diagnostics"),
      saveDiagnostics: (text: string) =>
        invoke<boolean>("desk_save_diagnostics", { text }),
    }
  : null;

/** What the on-device engine reports after loading a model. */
export type ModelInfo = {
  name: string;
  bytes: number;
  contextTokens: number;
  threads: number | null;
};
/** About how many tokens a text takes, to compare with the `inputTokens` of the
 * capabilities. Too high rather than too low. Only the app can tell. */
export function textTokens(text: string) {
  return invoke<number>("desk_text_tokens", { text });
}
/** On-device models; only the app (not the browser panel) can run them. */
export const nativeModels = isTauri()
  ? {
      /** Loads the pair into the engine, so it is validated and warm. */
      check(modelPath: string, tokenizerPath: string) {
        return invoke<ModelInfo>("desk_check_model", {
          modelPath,
          tokenizerPath,
        });
      },
      /** Lets the user choose a file. Null if they cancelled. */
      chooseFile(part: "model" | "tokenizer") {
        return invoke<string | null>("desk_choose_file", { part });
      },
      /** A picked file's lasting path (phones import a copy into the app). */
      useFile(path: string) {
        return invoke<string>("desk_use_file", { path });
      },
    }
  : null;
