import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { isMobileDevice } from "../phone";
import { desktopTools } from "./client";

/** A shared folder, by the name that phones show for it. */
export type PhoneFolder = { id: string; label: string; path: string };
export type PairedPhone = {
  id: string;
  name: string;
  /** The Tailscale login it was paired with. */
  login: string;
  mayApprove: boolean;
  /** It wants to approve notes, and the laptop has to compare the numbers. */
  asksToApprove: boolean;
  /** That request can't be allowed any more, but still keeps others out. */
  requestEnded: boolean;
  /** The shared folders that it may ask about. */
  folders: PhoneFolder[];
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
  /** The shared folders that can be allowed for a phone. */
  folders: PhoneFolder[];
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
      /** Opens the laptop's question. The answer shows in the status. */
      askApproving: (id: string) =>
        invoke<void>("phones_ask_approving", { id }),
      stopApproving: (id: string) =>
        invoke<void>("phones_stop_approving", { id }),
      /** Clears a request that has ended. The phone can start again. */
      dismissRequest: (id: string) =>
        invoke<void>("phones_dismiss_request", { id }),
      /** Opens the laptop's question about one folder. */
      askFolder: (id: string, grantId: string) =>
        invoke<void>("phones_ask_folder", { id, grantId }),
      stopFolder: (id: string, grantId: string) =>
        invoke<void>("phones_stop_folder", { id, grantId }),
      /** Removes every phone and gives this laptop a new key. */
      reset: () => invoke<void>("phones_reset"),
    }
  : null;

// ------------------------------------------------------- The phone's side
//
// These mirror `laptop.rs`, `companion.rs` and `remote.rs`. They don't
// implement `DeskHost`: a laptop's task must never reach the phone's own host.

export type RemoteState =
  | "queued"
  | "running"
  | "waiting-for-approval"
  | "cancelling"
  | "cancelled"
  | "completed"
  | "failed"
  | "interrupted"
  /** From a newer laptop. Offers nothing. */
  | "unknown";
export type RemoteSummary = {
  id: string;
  conversationId: string;
  title: string;
  state: RemoteState;
  sequence: number;
  error: string | null;
  cancellation: string;
  needsReview: boolean;
  model: string;
  /** The shared folder's name. */
  folder: string | null;
  /** The paired device that asked for it; null means the laptop. */
  requestedBy: string | null;
};
export type RemoteMessage = {
  id: string;
  role: "user" | "assistant" | "tool" | "host-note" | "unknown";
  text: string;
  interrupted: boolean;
  tool?: string;
  failed?: boolean;
  sources?: string[];
  unreadFile?: string;
  /** The model didn't get earlier files and pages, because a phone asked. */
  withheld?: boolean;
  /** The reply stopped at its length limit. */
  cutOff?: boolean;
  page?: { title: string; url: string };
};
export type RemoteApproval = {
  id: string;
  kind: "write-note" | "unknown";
  state: string;
  target: string;
  content: string;
  /** Goes back with a decision, so that it is about this very note. */
  binding: string;
  replacesFile: boolean;
  withoutReading: boolean;
  /** The user's message didn't ask for a note. */
  unrequested?: boolean;
  /** The files the task read before it. */
  readFiles?: string[];
  /** Why it has to be approved on the laptop. */
  laptopOnly:
    | "not-allowed"
    | "replaces-file"
    | "folder-not-shared"
    | "not-offered"
    | "unknown"
    | null;
};
/**
 * One note as the host keeps it for the user to read. The host signs this copy
 * and nothing newer, so this is what has to be on the screen.
 */
export type NoteReview = {
  id: string;
  task: string;
  laptop: string;
  folder: string;
  approval: RemoteApproval;
  /** What the system asks above Face ID. */
  question: string;
  hiddenCharacters: boolean;
};
export type RemoteTask = RemoteSummary & {
  messages: RemoteMessage[];
  approvals: RemoteApproval[];
};
export type Connection =
  | "connecting"
  | "connected"
  | "unreachable"
  | "not-the-laptop"
  | "other-account"
  | "update-phone"
  | "update-laptop"
  | "pair-again"
  | "removed"
  | "forgotten";
export type UnansweredRequest = {
  id: string;
  /** The task it is about. */
  task: string | null;
  /** What it decides about a note there, instead of stopping the task. */
  decision: "approve" | "deny" | null;
  /** The message it carries, and the conversation that it continues. */
  text: string | null;
  conversation: string | null;
  /** The ID of the folder that the message asks about. */
  folder: string | null;
  /** Deleted: it arrived, and its conversation was deleted there since. */
  delivery: "sending" | "checking" | "not-sent" | "deleted";
};
export type ApprovingState =
  /** No digits: the laptop hasn't confirmed lately that it still waits. */
  | { state: "waiting"; digits: string | null }
  | { state: "off" | "other" | "refused" | "allowed" | "key-gone" };
/** What became of a request that was sent. */
export type Sent = {
  /** The task to show; null when it is too long for the phone. */
  task: string | null;
  /** The message wasn't sent, because the conversation had changed. */
  changed: boolean;
};
/** A folder this phone may ask about. The laptop never sends its path. */
export type RemoteFolder = { id: string; label: string };
/** The laptop as this phone last saw it. Only in memory. */
export type LaptopView = {
  laptop: string;
  name: string;
  connection: Connection;
  tasks: RemoteSummary[];
  more: boolean;
  busy: boolean;
  /** Null until the laptop said which. An older one never does. */
  folders: RemoteFolder[] | null;
  /** The watched task, once it has arrived. */
  task: RemoteTask | null;
  live: boolean;
  notShown: "deleted" | "too-long" | "refused" | null;
  updatedAt: number | null;
  /** A request that got no answer. Only the user can send it again. */
  unanswered: UnansweredRequest | null;
  /** The laptop hasn't confirmed this phone's new key yet. */
  renewing: boolean;
  /** Whether this phone may approve notes. Null until the laptop was asked. */
  approving: ApprovingState | null;
  canStop: boolean;
  /** The notes of the watched task that can be refused from here. */
  canDeny: string[];
};
export type PairingStage =
  | { stage: "connecting" | "refused" | "expired" }
  | { stage: "confirm" | "no-answer"; digits: string }
  | { stage: "failed"; reason: string };
export type LaptopNotice = {
  kind: "listed-twice" | "still-listed" | "maybe-listed";
  laptop: string;
};
export type LaptopStatus = {
  canPair: boolean;
  /** The key is in a plain file: the Simulator. */
  softwareKey: boolean;
  laptop: LaptopView | null;
  pairing: PairingStage | null;
  notice: LaptopNotice | null;
};
type LaptopState = {
  /** Undefined until the host answered. Null in an app without this. */
  status: LaptopStatus | null | undefined;
  /** Why the status couldn't be read. */
  problem: string;
};

/** The host answers a refused call with one plain word; anything else is Tauri's. */
const isReason = (error: unknown): error is string =>
  typeof error === "string" && /^[a-z-]+$/.test(error);

/**
 * The laptop this phone is paired with. The host owns the connection, and this
 * only asks for its state again after each `companion-changed` event.
 */
class Laptop {
  private listeners = new Set<() => void>();
  private state: LaptopState = { status: undefined, problem: "" };
  private started = false;
  private reading = false;
  private stale = false;
  private leaving: Promise<unknown> = Promise.resolve();
  private showing: Promise<unknown> = Promise.resolve();

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    if (!this.started) {
      this.started = true;
      void this.start();
    }
    return () => {
      this.listeners.delete(listener);
    };
  };
  getState = () => this.state;
  private async start() {
    await this.read();
    if (this.state.status === null) return;
    // Not the host's own window events: iOS sends one for a glance at Control
    // Center too, with none for coming back from it.
    document.addEventListener("visibilitychange", () => {
      if (document.visibilityState === "visible")
        void this.leaving
          .then(() => invoke("companion_foreground"))
          .catch(() => {});
      else this.leaving = invoke("companion_background").catch(() => {});
    });
    await listen("companion-changed", () => void this.read()).catch(() => {});
    // Something may have changed before the listener was there.
    await this.read();
  }
  /** One read at a time, and one more if something changed during it. */
  private async read() {
    if (this.reading) {
      this.stale = true;
      return;
    }
    this.reading = true;
    do {
      this.stale = false;
      try {
        const status = await invoke<LaptopStatus | null>("companion_status");
        this.state = { status: status ?? null, problem: "" };
      } catch (error) {
        this.state = isReason(error)
          ? { ...this.state, problem: error }
          : { status: null, problem: "" };
      }
      this.listeners.forEach((listener) => listener());
    } while (this.stale);
    this.reading = false;
  }
  /** Shows a task and keeps it current; null shows none. Calls keep their order. */
  show(task: string | null) {
    const shown = this.showing.then(() =>
      task === null
        ? invoke<void>("companion_unwatch")
        : invoke<void>("companion_watch", { task }),
    );
    this.showing = shown.catch(() => {});
    return shown;
  }
  pair = (code: string, name: string) =>
    invoke<void>("companion_pair", { code, name });
  askAgain = () => invoke<void>("companion_ask_again");
  endPairing = () => invoke<void>("companion_end_pairing");
  dismissNotice = () => invoke<void>("companion_dismiss_notice");
  refresh = () => invoke<void>("companion_refresh");
  older = () => invoke<void>("companion_older");
  /** Asks which folders this phone may ask about now. */
  folders = () => invoke<void>("companion_folders");
  review = (approval: string) =>
    invoke<NoteReview>("companion_review", { approval });
  endReview = () => invoke<void>("companion_end_review");
  /** Asks the user with Face ID or the passcode. */
  approve = (review: string) => invoke<void>("companion_approve", { review });
  /** `binding` is that of the note on the screen. */
  deny = (approval: string, binding: string) =>
    invoke<void>("companion_deny", { approval, binding });
  /** Asks the laptop whether this phone may approve. */
  approving = () => invoke<void>("companion_approving");
  setUpApproving = () => invoke<void>("companion_set_up_approving");
  stop = (task: string) => invoke<void>("companion_stop", { task });
  /**
   * `after`: the conversation, and the last message the user saw there.
   * `folder`: the ID of one to read, for this message only.
   */
  send = (
    text: string,
    after: [string, string] | null,
    folder: string | null,
  ) => invoke<Sent>("companion_send", { text, after, folder });
  sendAgain = (operation: string) =>
    invoke<Sent>("companion_send_again", { operation });
  dismiss = (operation: string) =>
    invoke<void>("companion_dismiss", { operation });
  /** Gives this phone a new key for the laptop. */
  renew = () => invoke<void>("companion_renew");
  forget = () => invoke<void>("companion_forget");
}

/** Null on a laptop and in the browser. A release build's host has no such calls. */
export const pairedLaptop =
  isTauri() && isMobileDevice(navigator) ? new Laptop() : null;

export type LockReport = {
  verdict:
    | "ready"
    | "running"
    | "refused"
    | "not-unlocked"
    | "not-locked"
    | "signed"
    | "failed";
  /** How often the key was tried while the phone was locked. */
  whileLocked: number;
  error: string | null;
};
/**
 * Tries a key while the phone is locked, for a person to see the result. Only
 * debug builds for iOS answer; elsewhere the report is null.
 */
export const lockTest = {
  report: () => invoke<LockReport | null>("lock_test_report").catch(() => null),
  start: () => invoke<void>("lock_test_start"),
  /** Makes an approval key, asks the user, signs once, and deletes the key. */
  approvalKey: () => invoke<void>("approval_key_test"),
};

/** The camera, for the pairing code. Only the iOS app has it. */
export const scanner =
  isTauri() && isMobileDevice(navigator) && !/Android/.test(navigator.userAgent)
    ? {
        async allowed() {
          const { camera } = await invoke<{ camera: string }>(
            "plugin:barcode-scanner|request_permissions",
          );
          return camera === "granted";
        },
        /** The camera is drawn behind the page, which has to be see-through. */
        async scan() {
          const { content } = await invoke<{ content: string }>(
            "plugin:barcode-scanner|scan",
            { windowed: true, formats: ["QR_CODE"], cameraDirection: "back" },
          );
          return content;
        },
        cancel: () => invoke<void>("plugin:barcode-scanner|cancel"),
      }
    : null;
