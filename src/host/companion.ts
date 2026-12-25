import { invoke } from "@tauri-apps/api/core";
import { desktopTools } from "./client";

export type PairedPhone = {
  id: string;
  name: string;
  /** The Tailscale login it was paired with. */
  login: string;
  mayApprove: boolean;
  pairedAt: number;
  lastSeen: number | null;
  revokedAt: number | null;
};
export type PairingProgress = {
  id: string;
  state: "waiting" | "allowed" | "refused" | "expired" | "unknown";
  /** A phone used the code, and the laptop is asking about it. */
  asking: boolean;
  secondsLeft: number;
};
export type PhoneStatus = {
  /** The user turned phone access on. */
  enabled: boolean;
  /** Phones can connect now. */
  listening: boolean;
  /** Why it is on but not listening. */
  problem: string | null;
  address: string | null;
  /** Turns off the address that Tailscale publishes. */
  offCommand: string;
  phones: PairedPhone[];
  pairing: PairingProgress | null;
};
export type PhoneSetup = {
  port: number;
  /** The usual port was taken. */
  moved: boolean;
  command: string;
};
/** A pairing code. The host draws it, so no library here sees the secret. */
export type PairingCode = {
  id: string;
  text: string;
  size: number;
  path: string;
};

/**
 * The laptop's controls for paired phones. Only the user can let a phone in,
 * in a dialog the host opens; there is deliberately no call for it here.
 */
export const pairedPhones = desktopTools
  ? {
      /** Null when this app has no phone access, as in release builds. */
      status: () => invoke<PhoneStatus | null>("phones_status"),
      setup: () => invoke<PhoneSetup>("phones_setup"),
      turnOn: (port: number, address: string) =>
        invoke<void>("phones_turn_on", { port, address }),
      retry: () => invoke<void>("phones_retry"),
      turnOff: () => invoke<void>("phones_turn_off"),
      pair: () => invoke<PairingCode>("phones_pair"),
      endPairing: () => invoke<void>("phones_end_pairing"),
      rename: (id: string, name: string) =>
        invoke<void>("phones_rename", { id, name }),
      remove: (id: string) => invoke<void>("phones_remove", { id }),
      /** Removes every phone and gives this laptop a new key. */
      reset: () => invoke<void>("phones_reset"),
    }
  : null;
