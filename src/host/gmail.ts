import { invoke } from "@tauri-apps/api/core";
import { desktopTools } from "./client";

/** What the host tells about the user's Gmail. It never holds a token. */
export type GmailStatus = {
  /** The user's own Google client is stored. */
  client: boolean;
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

/** Only macOS debug builds have these commands so far. */
export const gmail = desktopTools
  ? {
      status: () => invoke<GmailStatus>("gmail_status"),
      setClient: (id: string, secret: string) =>
        invoke<void>("gmail_set_client", { id, secret }),
      removeClient: () => invoke<void>("gmail_remove_client"),
      /** Opens Google's page in the browser. The status says how it went. */
      signIn: () => invoke<void>("gmail_sign_in"),
      /** Returns once access that Google already gave has ended again. */
      cancel: () => invoke<void>("gmail_cancel"),
      /**
       * Not revoked means that Google didn't confirm it, and not deleted that
       * the key is still on this Mac.
       */
      disconnect: () =>
        invoke<{ revoked: boolean; deleted: boolean }>("gmail_disconnect"),
    }
  : null;
