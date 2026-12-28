import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { Submit, Task } from "./contract";
import { desk, desktopTools } from "./client";

/** What the host tells about the user's Gmail. It never holds a token. */
export type GmailStatus = {
  /** The user's own Google client is stored. It is used before a built-in one. */
  client: boolean;
  /** This build of the app carries a Google client. */
  builtIn: boolean;
  account: string | null;
  /** The account's sign-in no longer works. */
  expired: boolean;
  signingIn: boolean;
  /** What went wrong last. */
  problem: string | null;
  /**
   * The user disconnected the account, but its key couldn't be deleted.
   * Revoked means that Google confirmed the end of the access.
   */
  leftover: { revoked: boolean } | null;
};

/** Said when text from mail was removed, but the storage couldn't be compacted. */
export const LEFT_IN_STORAGE =
  "Parts of the text may stay in the app’s storage until Flare Desk opens again.";

/** Only macOS debug builds have these commands so far. */
export const gmail = desktopTools
  ? {
      status: () => invoke<GmailStatus>("gmail_status"),
      setClient: (id: string, secret: string) =>
        invoke<void>("gmail_set_client", { id, secret }),
      /** Google's page that makes a client, in the browser. */
      openSetup: () => invoke<void>("gmail_open_setup"),
      /**
       * The host lets the user choose Google's file and reads it, so that the
       * secret never gets here. False if they chose none.
       */
      chooseClient: () => invoke<boolean>("gmail_choose_client"),
      /** The same with the file that was dropped on the window last. */
      dropClient: () => invoke<boolean>("gmail_drop_client"),
      /** Tells when a file is dragged over the window or away, and dropped. */
      onDrop: (over: (over: boolean) => void, dropped: () => void) => {
        // Ending a listener takes a moment, in which it hears more.
        let ended = false;
        const listening = [
          listen("tauri://drag-enter", () => !ended && over(true)),
          listen("tauri://drag-leave", () => !ended && over(false)),
          listen("tauri://drag-drop", () => {
            if (ended) return;
            over(false);
            dropped();
          }),
        ];
        return () => {
          ended = true;
          for (const one of listening)
            void one.then((stop) => stop()).catch(() => undefined);
        };
      },
      removeClient: () => invoke<void>("gmail_remove_client"),
      /** Opens Google's page in the browser. The status says how it went. */
      signIn: () => invoke<void>("gmail_sign_in"),
      /** Returns once access that Google already gave has ended again. */
      cancel: () => invoke<void>("gmail_cancel"),
      /**
       * Not revoked means that Google didn't confirm it, not deleted that the
       * key is still on this Mac, and not cleared that answers from mail are.
       * Not compacted means that parts of them may be in the storage's file.
       */
      disconnect: async () => {
        const ended = await invoke<{
          revoked: boolean;
          deleted: boolean;
          cleared: boolean;
          compacted: boolean;
        }>("gmail_disconnect");
        await desk.refresh();
        return ended;
      },
      /** The same as `desk.submit`, for a question about the user's mail. */
      ask: async (input: Submit) => {
        const task = await invoke<Task>("gmail_ask", { input });
        await desk.refresh();
        return task;
      },
      /** Opens an email that an answer used, in the browser. */
      open: (conversationId: string, id: string) =>
        invoke<void>("gmail_open", { conversationId, id }),
    }
  : null;
