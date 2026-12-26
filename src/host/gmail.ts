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
  /** Why the last sign-in failed. */
  problem: string | null;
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
      cancel: () => invoke<void>("gmail_cancel"),
      /** Not revoked means that Google didn't confirm it. */
      disconnect: () => invoke<{ revoked: boolean }>("gmail_disconnect"),
    }
  : null;
