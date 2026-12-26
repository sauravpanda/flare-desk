import {
  memo,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type FormEvent,
  type ReactNode,
} from "react";
import {
  AlertTriangle,
  ArrowLeft,
  ArrowUp,
  Camera,
  ChevronDown,
  ChevronRight,
  FilePen,
  FileX,
  Flame,
  Laptop,
  Scissors,
  Square,
  Wrench,
} from "lucide-react";
import Markdown from "react-markdown";
import {
  lockTest,
  pairedLaptop,
  scanner,
  type LaptopNotice,
  type LaptopView,
  type LockReport,
  type NoteReview,
  type PairingStage,
  type RemoteApproval,
  type RemoteFolder,
  type RemoteMessage,
  type RemoteState,
  type RemoteSummary,
  type RemoteTask,
} from "./host/companion";
import { cutOffNote, markdownComponents, useFollowEnd } from "./MessageList";
import { fileList } from "./ToolActivity";

const REFRESH_MS = 10_000;
/** How often to ask whether the laptop's user answered. */
const ASK_MS = 3_000;
const stateNames: Record<RemoteState, string> = {
  queued: "Waiting to start",
  running: "Running",
  "waiting-for-approval": "Waiting for approval",
  cancelling: "Stopping",
  cancelled: "Stopped",
  completed: "Done",
  failed: "Failed",
  interrupted: "Interrupted",
  unknown: "Unknown state",
};
const isActive = (state: RemoteState) =>
  ["queued", "running", "waiting-for-approval", "cancelling"].includes(state);
const time = (ms: number) =>
  new Date(ms).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });

/** What the host's word for a problem means. `laptop` is its name. */
function explain(error: unknown, laptop = "the laptop") {
  const reasons: Record<string, string> = {
    unreachable: `Can’t reach ${laptop}. Check that it is awake, Flare Desk is open, and Tailscale is on for both.`,
    unanswered: `${laptop} didn’t answer. Try again.`,
    "not-the-laptop":
      "That isn’t the laptop the code or this pairing belongs to.",
    "update-phone": "Update Flare Desk on this phone.",
    "update-laptop": `Update Flare Desk on ${laptop}.`,
    "other-laptop": `That code is from another laptop. Forget ${laptop} first.`,
    "no-key-store": "This phone has no safe place for its key yet.",
    key: "This phone’s key can’t be used. Unlock the phone and try again.",
    storage: "This phone’s storage failed. Restart the app and try again.",
    "bad-code":
      "That isn’t a pairing code. Copy all of it from Settings → Phones on your laptop.",
    "bad-name": "Use a name of up to 64 plain characters.",
    "pairing-used": "Another phone used this code. Make a new one.",
    unauthorized: "The code is no longer valid. Make a new one.",
    "identity-changed":
      "This phone is signed in to Tailscale with another account.",
    revoked: `This phone was removed from ${laptop}.`,
    forbidden: `${laptop} doesn’t allow this phone to do that.`,
    "folder-forbidden": `${laptop} doesn’t let this phone ask about that folder now. Choose another folder or none, or allow it there in Settings → Phones.`,
    "folders-unavailable": `The model on ${laptop} can’t read folders. Send without a folder, or choose another model there.`,
    "not-found": `The task isn’t on ${laptop} any more.`,
    deleted: `The task isn’t on ${laptop} any more.`,
    "too-many-requests": `${laptop} is busy with other requests. Try again in a moment.`,
    busy: `${laptop} is working on another task, or this conversation waits for an answer there. Send it when that is done.`,
    "conversation-changed": `This conversation has changed on ${laptop}. Read it, then send again.`,
    "too-large": "This is too long to send.",
    "key-waiting": `${laptop} already has a request to approve notes from this phone. Refuse or dismiss it there, in Settings → Phones, or wait five minutes. If you didn’t start it, remove this phone there and pair it again.`,
    "approval-waiting": `First answer the request to approve notes on ${laptop}. A new key would end it.`,
    "busy-deciding": `${laptop} is working on another task. Nothing was decided. Try again when that is done.`,
    renewing:
      "This phone’s key is still being changed. Nothing was sent. Try again in a moment.",
    "signature-expired":
      "It took too long to confirm. Nothing was approved. Try again.",
    "approval-changed": `This note has changed on ${laptop}. Go back and read it again.`,
    "already-decided": "This note was already decided.",
    cancelled: "You didn’t confirm it. Nothing was approved.",
    "not-recognized":
      "Neither Face ID nor the passcode recognized you. Nothing was approved.",
    "locked-out":
      "There were too many wrong tries. Nothing was approved. Lock the phone, unlock it with your passcode, and try again.",
    "no-passcode":
      "Approving needs a phone with a passcode. Set one in the iPhone’s Settings.",
    "approval-key-gone":
      "This phone’s key for approving is gone. That happens when the passcode is turned off. Nothing was approved. Set up approving again.",
    "approval-key":
      "This phone’s key for approving can’t be used. Nothing was approved. Try again.",
    unsettled: "Settle the request before this one first.",
  };
  return (
    (typeof error === "string" && reasons[error]) ||
    `Something went wrong with ${laptop}. Try again.`
  );
}

/** A problem that only pairing again can solve. */
const needsPairing = ({ connection }: LaptopView) =>
  ["not-the-laptop", "pair-again", "removed"].includes(connection);
function connectionText({ connection, name, task }: LaptopView) {
  switch (connection) {
    case "connecting":
      return `Connecting to ${name}…`;
    case "connected":
      return `Connected to ${name}`;
    case "unreachable":
      return task && isActive(task.state)
        ? `Connection lost. Losing it doesn’t stop the task on ${name}.`
        : explain("unreachable", name);
    case "not-the-laptop":
      return "This is not the laptop you paired with. Nothing was sent.";
    case "other-account":
      return explain("identity-changed");
    case "update-phone":
    case "update-laptop":
      return explain(connection, name);
    case "pair-again":
      return `${name} doesn’t know this phone any more.`;
    case "removed":
      return `This phone was removed from ${name}.`;
    case "forgotten":
      return `${name} isn’t fully removed from this phone yet.`;
  }
}

/** One action at a time, and what went wrong with the last one. */
function useAction(laptop?: string) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  async function run(action: () => Promise<unknown>) {
    setBusy(true);
    setError("");
    try {
      await action();
    } catch (problem) {
      setError(explain(problem, laptop));
    } finally {
      setBusy(false);
    }
  }
  return { busy, error, run, setError };
}
const Alert = ({ text }: { text: string }) =>
  text ? (
    <p role="alert" className="companion-error">
      {text}
    </p>
  ) : null;

/** A heading that takes the focus when its screen opens, for screen readers. */
function ScreenTitle({ children }: { children: ReactNode }) {
  const title = useRef<HTMLHeadingElement>(null);
  useEffect(() => title.current?.focus({ preventScroll: true }), []);
  return (
    <h1 ref={title} tabIndex={-1}>
      {children}
    </h1>
  );
}

// ------------------------------------------------------------------ Pairing

/** The camera's picture is behind the page, so all but this is hidden. */
function ScanDialog({ onCancel }: { onCancel: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  useLayoutEffect(() => {
    const root = document.documentElement;
    root.classList.add("scanning");
    dialog.current?.showModal();
    return () => root.classList.remove("scanning");
  }, []);
  return (
    <dialog
      ref={dialog}
      className="scan-dialog"
      aria-labelledby="scan-title"
      onCancel={(e) => {
        e.preventDefault();
        onCancel();
      }}
    >
      <p id="scan-title">Point the camera at the code on your laptop.</p>
      <button type="button" className="secondary" onClick={onCancel}>
        Cancel
      </button>
    </dialog>
  );
}

const usualName = () =>
  /iPad|Macintosh/.test(navigator.userAgent)
    ? "iPad"
    : /Android/.test(navigator.userAgent)
      ? "Android phone"
      : "iPhone";

function PairForm({
  laptop,
  softwareKey,
}: {
  laptop?: string;
  softwareKey: boolean;
}) {
  const [code, setCode] = useState("");
  const [name, setName] = useState(usualName);
  const [scanning, setScanning] = useState(false);
  const { busy, error, run, setError } = useAction(laptop);
  const scan = useRef(0);
  // Leaving the screen turns the camera off.
  useEffect(
    () => () => {
      if (scan.current) void scanner?.cancel().catch(() => {});
    },
    [],
  );
  const pair = (text: string) =>
    run(() => pairedLaptop!.pair(text, name.trim()));
  async function startScan() {
    const number = Date.now();
    scan.current = number;
    setError("");
    try {
      const allowed = await scanner!.allowed();
      if (scan.current !== number) return;
      if (!allowed) {
        scan.current = 0;
        setError(
          "Flare Desk may not use the camera. Allow it in the Settings app, or paste the code.",
        );
        return;
      }
      setScanning(true);
      const text = await scanner!.scan();
      if (scan.current !== number) return;
      endScan();
      await pair(text);
    } catch {
      // Cancelling ends here too, after it has cleared the number.
      if (scan.current !== number) return;
      endScan();
      setError("The camera didn’t start. Paste the code instead.");
    }
  }
  function endScan() {
    scan.current = 0;
    setScanning(false);
  }
  function submit(e: FormEvent) {
    e.preventDefault();
    if (!busy && code.trim() && name.trim()) void pair(code);
  }
  return (
    <form className="companion-pair" onSubmit={submit}>
      <p>On your laptop, open Settings → Phones and choose “Pair a phone”.</p>
      <label>
        This phone’s name on the laptop
        <input
          required
          maxLength={64}
          autoComplete="off"
          value={name}
          onChange={(e) => setName(e.target.value)}
        />
      </label>
      {/* The Simulator, the only app with such a key, has no camera. */}
      {scanner && !softwareKey && (
        <button
          type="button"
          className="primary"
          disabled={busy || !name.trim()}
          onClick={() => void startScan()}
        >
          <Camera size={16} aria-hidden="true" /> Scan the code
        </button>
      )}
      <label>
        {scanner && !softwareKey
          ? "Or paste the code as text"
          : "Paste the code as text"}
        <textarea
          rows={3}
          value={code}
          autoCapitalize="off"
          autoComplete="off"
          autoCorrect="off"
          spellCheck={false}
          onChange={(e) => setCode(e.target.value)}
        />
      </label>
      <button
        type="submit"
        className="secondary"
        disabled={busy || !code.trim() || !name.trim()}
      >
        Pair with this code
      </button>
      <Alert text={error} />
      {scanning && (
        <ScanDialog
          onCancel={() => {
            endScan();
            void scanner!.cancel().catch(() => {});
          }}
        />
      )}
    </form>
  );
}

function Digits({ digits }: { digits: string }) {
  return (
    <p className="companion-digits">
      <span aria-hidden="true">
        {digits.slice(0, 3)} {digits.slice(3)}
      </span>
      <span className="visually-hidden">
        Digits: {digits.split("").join(" ")}
      </span>
    </p>
  );
}

function PairingProgress({
  progress,
  laptop,
}: {
  progress: PairingStage;
  laptop?: string;
}) {
  const digits = "digits" in progress ? progress.digits : "";
  const text = {
    connecting: "Connecting to your laptop…",
    confirm:
      "Confirm on your laptop. Allow it only if it shows the same digits.",
    "no-answer":
      "Your laptop stopped answering. If you allowed this phone there, try again.",
    refused: "Your laptop said no.",
    expired: "The code has expired. Make a new one on your laptop.",
    failed: progress.stage === "failed" ? explain(progress.reason, laptop) : "",
  }[progress.stage];
  const waiting = ["connecting", "confirm"].includes(progress.stage);
  return (
    <section className="companion-pair" aria-labelledby="pairing-title">
      <ScreenTitle>
        <span id="pairing-title">Pairing with your laptop</span>
      </ScreenTitle>
      <p role="status">{text}</p>
      {digits && <Digits digits={digits} />}
      <div className="companion-actions">
        {progress.stage === "no-answer" && (
          <button
            type="button"
            className="primary"
            onClick={() => void pairedLaptop!.askAgain().catch(() => {})}
          >
            Try again
          </button>
        )}
        <button
          type="button"
          className="secondary"
          onClick={() => void pairedLaptop!.endPairing().catch(() => {})}
        >
          {waiting || progress.stage === "no-answer" ? "Cancel" : "Back"}
        </button>
      </div>
    </section>
  );
}

function Notice({ notice }: { notice: LaptopNotice }) {
  const { laptop, kind } = notice;
  const text = {
    "listed-twice": `${laptop} may still list this phone from before as well. You can remove the old entry there, in Settings → Phones.`,
    "still-listed": `${laptop} was forgotten here but still lists this phone. Remove it there too, in Settings → Phones.`,
    "maybe-listed": `${laptop} was forgotten here but may still list this phone. Check there, in Settings → Phones.`,
  }[kind];
  return (
    <div className="companion-note" role="status">
      <p>{text}</p>
      <button
        type="button"
        className="secondary"
        onClick={() => void pairedLaptop!.dismissNotice().catch(() => {})}
      >
        OK
      </button>
    </div>
  );
}

// --------------------------------------------------------------- The laptop

function ConnectionLine({ laptop }: { laptop: LaptopView }) {
  const { connection, name, updatedAt } = laptop;
  const { busy, run } = useAction(name);
  const connected = connection === "connected";
  return (
    <div className={`companion-connection ${connected ? "is-connected" : ""}`}>
      <p role="status">{connectionText(laptop)}</p>
      {!connected && updatedAt !== null && (
        <small>Last updated at {time(updatedAt)}</small>
      )}
      {[
        "unreachable",
        "other-account",
        "update-phone",
        "update-laptop",
      ].includes(connection) && (
        <button
          type="button"
          className="secondary"
          disabled={busy}
          // What comes of it is shown as the connection.
          onClick={() =>
            void run(() => pairedLaptop!.refresh().catch(() => {}))
          }
        >
          {busy ? "Trying…" : "Try again"}
        </button>
      )}
    </div>
  );
}

/** A request that got no answer: to stop a task, or a message. */
function Unanswered({
  laptop,
  onOpen,
}: {
  laptop: LaptopView;
  onOpen: OpenTask;
}) {
  const { name, unanswered, tasks, folders } = laptop;
  const { busy, error, run } = useAction(name);
  // While it is on its way, the message box says so.
  if (!unanswered || unanswered.delivery === "sending") return null;
  const { id, text, delivery, decision } = unanswered;
  const message = text !== null;
  const folder = folders?.find((f) => f.id === unanswered.folder);
  const title = tasks.find((t) => t.id === unanswered.task)?.title;
  const what = message
    ? "your message"
    : decision
      ? `your answer about the note${title ? ` in “${title}”` : ""}`
      : title
        ? `the request to stop “${title}”`
        : "your request";
  const dismiss = () => void run(() => pairedLaptop!.dismiss(id));
  return (
    <div className="companion-note">
      <p role="status">
        {
          {
            checking: `Checking whether ${name} got ${what}…`,
            "not-sent": decision
              ? `${name} didn’t get ${what}. Nothing was decided, and the note still waits.`
              : `${name} didn’t get ${what}. Send it again?`,
            deleted: `${name} got ${what}, but its conversation was deleted there since.`,
          }[delivery]
        }
      </p>
      {message && <blockquote>{text}</blockquote>}
      {unanswered.folder && (
        <p>
          {folder
            ? `Folder: ${folder.label}`
            : folders
              ? "It has a folder that this phone may not ask about now."
              : `It has a folder on ${name}.`}
        </p>
      )}
      {message && delivery === "checking" && (
        <p>
          If you stop checking, {name} may still get it and answer it. Sending
          it again could then start it twice.
        </p>
      )}
      {message && delivery !== "not-sent" && (
        <button
          type="button"
          className="secondary"
          disabled={busy}
          onClick={dismiss}
        >
          {delivery === "deleted" ? "OK" : "Stop checking"}
        </button>
      )}
      {delivery === "not-sent" && decision && (
        <button
          type="button"
          className="secondary"
          disabled={busy}
          onClick={dismiss}
        >
          OK
        </button>
      )}
      {delivery === "not-sent" && !decision && (
        <div className="companion-actions">
          <button
            type="button"
            className="primary"
            disabled={busy}
            onClick={() =>
              void run(async () => {
                const sent = await pairedLaptop!
                  .sendAgain(id)
                  .catch((problem) => {
                    throw aboutFolder(problem, unanswered.folder);
                  });
                if (message && sent.task) onOpen(sent.task, sent.changed);
              })
            }
          >
            Send again
          </button>
          <button
            type="button"
            className="secondary"
            disabled={busy}
            onClick={() =>
              void run(async () => {
                await pairedLaptop!.dismiss(id);
                // Back into its message box, for the user to change or keep.
                const place = placeOf(laptop, unanswered.conversation);
                if (message && !drafts.at(place).text.trim())
                  drafts.set(place, {
                    text,
                    folder:
                      folder ??
                      (unanswered.folder ? unnamed(unanswered.folder) : null),
                  });
              })
            }
          >
            Don’t send
          </button>
        </div>
      )}
      <Alert text={error} />
    </div>
  );
}

/**
 * A new key for this phone. An answer that got lost needs nothing from the
 * user: the host asks about the same key again with every refresh.
 */
function RenewKey({ laptop }: { laptop: LaptopView }) {
  const { name, renewing } = laptop;
  // A new key would end the request on the laptop.
  const waits = laptop.approving?.state === "waiting";
  const { busy, error, run } = useAction(name);
  const [renewed, setRenewed] = useState(false);
  async function renew() {
    setRenewed(false);
    try {
      await pairedLaptop!.renew();
    } catch (problem) {
      // The note below says so.
      if (problem === "unanswered") return;
      throw problem;
    }
    setRenewed(true);
  }
  return (
    <div className="companion-key">
      <button
        type="button"
        className="secondary"
        disabled={
          busy || renewing || waits || laptop.connection !== "connected"
        }
        onClick={() => void run(renew)}
      >
        {busy ? "Renewing…" : "Renew this phone’s key"}
      </button>
      <p role="status">
        {busy
          ? ""
          : renewing
            ? `${name} hasn’t confirmed this phone’s new key yet. The phone asks again by itself. Until then it keeps both keys.`
            : renewed
              ? "This phone has a new key."
              : ""}
      </p>
      <Alert text={error} />
    </div>
  );
}
/**
 * Lets this phone approve notes. The user compares six digits on both devices,
 * and says yes on the laptop.
 */
function SetUpApproving({ laptop }: { laptop: LaptopView }) {
  const { name, approving } = laptop;
  const { busy, error, run } = useAction(name);
  const connected = laptop.connection === "connected";
  const state = approving?.state;
  const asking = state === "waiting" || state === "other";
  // Nobody answered in time, or the laptop was restarted.
  const [waited, setWaited] = useState(false);
  if (asking && !waited) setWaited(true);
  if ((state === "allowed" || state === "refused") && waited) setWaited(false);
  useEffect(() => {
    if (!connected || busy) return;
    let timer: ReturnType<typeof setTimeout>;
    let current = true;
    async function ask() {
      if (document.visibilityState === "visible")
        await pairedLaptop!.approving().catch(() => {});
      if (current && asking) timer = setTimeout(ask, ASK_MS);
    }
    timer = setTimeout(ask, asking ? ASK_MS : 0);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [connected, asking, busy]);
  if (!state) return null;
  const text = {
    off: waited
      ? `Nobody answered on ${name} in time. Set it up again.`
      : "This phone can’t approve notes yet. Once it is set up, each one needs Face ID or your passcode.",
    waiting:
      approving?.state === "waiting" && approving.digits
        ? `On ${name}, open Settings → Phones and choose “Compare numbers…”. Choose Allow only if it shows these numbers:`
        : `Asking ${name} whether the request still waits…`,
    other: `A request to approve notes waits on ${name} under this phone’s name, but this app didn’t send it. There, open Settings → Phones, choose “Compare numbers…” and then “Don’t Allow”, or wait five minutes. If you didn’t start it, remove this phone there and pair it again.`,
    refused: `It wasn’t allowed on ${name}.`,
    allowed: `This phone can approve new notes on ${name}. Each one needs Face ID or your passcode. You can stop that in Settings → Phones there.`,
    "key-gone":
      "This phone’s key for approving is gone, so it can’t approve notes. That happens when the passcode is turned off.",
  }[state];
  return (
    <section className="companion-key" aria-label="Approving notes">
      <p role="status">{text}</p>
      {approving?.state === "waiting" && approving.digits && (
        <Digits digits={approving.digits} />
      )}
      {!asking && state !== "allowed" && (
        <button
          type="button"
          className="secondary"
          disabled={busy || !connected}
          onClick={() => void run(() => pairedLaptop!.setUpApproving())}
        >
          {busy ? "Setting up…" : "Set up approving"}
        </button>
      )}
      <Alert text={error} />
    </section>
  );
}

function Forget({ name }: { name: string }) {
  const [asking, setAsking] = useState(false);
  const { busy, error, run } = useAction(name);
  return (
    <div className="companion-forget">
      {asking ? (
        <>
          <p>
            Forget {name}? Its tasks and conversations stay there. To see them
            here again, you have to pair again.
          </p>
          <div className="companion-actions">
            <button
              type="button"
              className="secondary danger"
              disabled={busy}
              onClick={() => void run(() => pairedLaptop!.forget())}
            >
              {busy ? "Forgetting…" : `Forget ${name}`}
            </button>
            <button
              type="button"
              className="secondary"
              autoFocus
              disabled={busy}
              onClick={() => setAsking(false)}
            >
              Keep it
            </button>
          </div>
        </>
      ) : (
        <button
          type="button"
          className="secondary"
          onClick={() => setAsking(true)}
        >
          Forget this laptop…
        </button>
      )}
      <Alert text={error} />
    </div>
  );
}

/**
 * For a person with an iPhone, without a laptop. The page notices that it is
 * hidden in the same way as when it drops the connection to a laptop, so this
 * shows whether an approval would be lost while iOS asks for the passcode.
 */
function ApprovalKeyTest() {
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  async function test() {
    let left = false;
    const look = () => {
      left ||= document.visibilityState === "hidden";
    };
    setBusy(true);
    setText("");
    document.addEventListener("visibilitychange", look);
    const result = await lockTest.approvalKey().then(
      () => "As it should be: the key signed once, and it is deleted.",
      (error: unknown) => `Not signed: ${String(error)}`,
    );
    document.removeEventListener("visibilitychange", look);
    setText(
      `${result} ${left ? "Meanwhile the app counted as left, which would end an approval." : "The app stayed open the whole time."}`,
    );
    setBusy(false);
  }
  return (
    <>
      <button
        type="button"
        className="secondary"
        disabled={busy}
        onClick={() => void test()}
      >
        Debug: test an approval key
      </button>
      <p role="status">{text}</p>
    </>
  );
}

/** For a person with a real iPhone. docs/real-device-test.md has the steps. */
function LockTest() {
  const [report, setReport] = useState<LockReport | null>(null);
  const { busy, error, run } = useAction();
  const read = async () => setReport((await lockTest.report()) ?? null);
  const running = report?.verdict === "running";
  useEffect(() => void read(), []);
  // One read at a time, and none once the result is there: a late answer could
  // be about the next test.
  useEffect(() => {
    if (!running) return;
    let timer = setTimeout(again, 1000);
    let current = true;
    async function again() {
      const now = await lockTest.report();
      if (!current) return;
      if (now) setReport(now);
      timer = setTimeout(again, 1000);
    }
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [running]);
  if (!report) return null;
  const times = `${report.whileLocked} ${report.whileLocked === 1 ? "try" : "tries"} while locked`;
  const text = {
    ready: "",
    running: "Lock the phone now. Unlock it after 30 seconds.",
    refused: `As it should be: iOS refused the key while the phone was locked, and it works again now (${times}).`,
    "not-unlocked": `iOS refused the key while the phone was locked, but it was not tried again after that (${times}).`,
    "not-locked":
      "Not tested: the phone didn’t count as locked. It needs a passcode, and about 30 seconds.",
    signed: `Wrong: the key could be used while the phone was locked (${times}).`,
    failed: `Wrong: ${report.error ?? "the key failed."} (${times})`,
  }[report.verdict];
  return (
    <section className="companion-key" aria-label="Debug test">
      <button
        type="button"
        className="secondary"
        disabled={busy || running}
        onClick={() =>
          void run(async () => {
            await lockTest.start();
            await read();
          })
        }
      >
        Debug: test the key while locked
      </button>
      <p role="status">{text}</p>
      <Alert text={error} />
      <ApprovalKeyTest />
    </section>
  );
}

const summaryLine = (task: RemoteSummary) =>
  [
    task.needsReview ? "Needs your review there" : stateNames[task.state],
    task.folder && `Folder: ${task.folder}`,
    task.requestedBy && `From ${task.requestedBy}`,
  ]
    .filter(Boolean)
    .join(" · ");

function TaskList({
  laptop,
  returnTo,
  onOpen,
}: {
  laptop: LaptopView;
  /** The task that was open, which gets the focus back. */
  returnTo: string | null;
  onOpen: (task: string) => void;
}) {
  const { name, tasks, more, connection } = laptop;
  const { busy, error, run } = useAction(name);
  const before = useRef<HTMLButtonElement>(null);
  useEffect(() => before.current?.focus(), []);
  const connected = connection === "connected";
  return (
    <section aria-label={`Tasks on ${name}`}>
      <h2>Tasks on {name}</h2>
      {tasks.length > 0 ? (
        <ul className="companion-tasks">
          {tasks.map((task) => (
            <li key={task.id}>
              <button
                type="button"
                ref={task.id === returnTo ? before : undefined}
                onClick={() => onOpen(task.id)}
              >
                <span>
                  <strong>{task.title}</strong>
                  <small>{summaryLine(task)}</small>
                </span>
                <ChevronRight size={16} aria-hidden="true" />
              </button>
            </li>
          ))}
        </ul>
      ) : (
        <p>
          {connected
            ? `No tasks on ${name} yet.`
            : `Tasks appear here once this phone reaches ${name}.`}
        </p>
      )}
      {more && (
        <button
          type="button"
          className="secondary"
          disabled={busy || !connected}
          onClick={() => void run(() => pairedLaptop!.older())}
        >
          {busy ? "Loading…" : "Show older tasks"}
        </button>
      )}
      <Alert text={error} />
    </section>
  );
}

// ---------------------------------------------------------------- Messages

/** The laptop takes this many bytes. */
const MAX_TEXT = 32 * 1024;
const encoder = new TextEncoder();
/** A message that isn't sent, and the folder chosen for it. */
type Draft = { text: string; folder: RemoteFolder | null };
const unnamed = (id: string): RemoteFolder => ({ id, label: "That folder" });
const noDraft: Draft = { text: "", folder: null };
/** What was typed and not sent, by laptop and conversation, until the app ends. */
const drafts = {
  kept: new Map<string, Draft>(),
  listeners: new Set<() => void>(),
  subscribe(listener: () => void) {
    drafts.listeners.add(listener);
    return () => {
      drafts.listeners.delete(listener);
    };
  },
  at: (place: string) => drafts.kept.get(place) ?? noDraft,
  set(place: string, draft: Draft) {
    drafts.kept.set(place, draft);
    drafts.listeners.forEach((listener) => listener());
  },
  /** Without the pairing, the laptop's names go. The user's words stay. */
  dropNames() {
    drafts.kept.forEach(({ text, folder }, place) => {
      if (folder) drafts.set(place, { text, folder: unnamed(folder.id) });
    });
  },
};
const placeOf = (laptop: LaptopView, conversation?: string | null) =>
  `${laptop.laptop}/${conversation ?? ""}`;
/** Opens a task, with a word when its conversation wasn't as the user saw it. */
type OpenTask = (task: string, changed?: boolean) => void;

/** The laptop's "forbidden" doesn't say that it is about the folder. */
const aboutFolder = (problem: unknown, folder: string | null) =>
  problem === "forbidden" && folder ? "folder-forbidden" : problem;

/** Keeps the list of folders current while a message box is shown. */
function useFolders(connected: boolean) {
  useEffect(() => {
    if (!connected) return;
    let timer: ReturnType<typeof setTimeout>;
    let current = true;
    async function ask() {
      if (document.visibilityState === "visible")
        await pairedLaptop!.folders().catch(() => {});
      if (current) timer = setTimeout(askIfNone, REFRESH_MS);
    }
    // The user may be allowing one on the laptop right now. A folder that was
    // taken away is refused there, and then the host loads the list again.
    function askIfNone() {
      const { status } = pairedLaptop!.getState();
      if (status?.laptop?.folders?.length)
        timer = setTimeout(askIfNone, REFRESH_MS);
      else void ask();
    }
    timer = setTimeout(ask, 0);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [connected]);
}

/** Which folder the laptop reads for this one message. */
function FolderChoice({
  laptop: { name, folders },
  chosen,
  gone,
  disabled,
  onChoose,
}: {
  laptop: LaptopView;
  chosen: RemoteFolder | null;
  /** The laptop doesn't list the chosen one any more. */
  gone: boolean;
  disabled: boolean;
  onChoose: (folder: RemoteFolder | null) => void;
}) {
  if (!folders?.length && !chosen) return null;
  const listed = folders?.some((f) => f.id === chosen?.id);
  return (
    <div className="companion-folder">
      <label htmlFor="companion-folder">Folder</label>
      <span>
        <select
          id="companion-folder"
          aria-describedby={chosen ? "companion-folder-note" : undefined}
          value={chosen?.id ?? ""}
          disabled={disabled}
          onChange={(e) =>
            onChoose(folders?.find((f) => f.id === e.target.value) ?? null)
          }
        >
          <option value="">None</option>
          {chosen && !listed && (
            <option value={chosen.id} disabled>
              {chosen.label}
              {gone && " (not allowed now)"}
            </option>
          )}
          {folders?.map(({ id, label }) => (
            <option key={id} value={id}>
              {label}
            </option>
          ))}
        </select>
        <ChevronDown size={16} aria-hidden="true" />
      </span>
      {chosen && !gone && (
        <small id="companion-folder-note">
          {name} reads “{chosen.label}” for this message only. All phones paired
          with it can read the answer.
        </small>
      )}
    </div>
  );
}

/** Sends a message to the laptop: a new conversation, or the next in one. */
function Composer({
  laptop,
  task,
  onOpen,
}: {
  laptop: LaptopView;
  /** The conversation it continues, as shown. */
  task?: RemoteTask;
  onOpen: OpenTask;
}) {
  const { name, connection, unanswered, folders } = laptop;
  const connected = connection === "connected";
  const place = placeOf(laptop, task?.conversationId);
  const draft = useSyncExternalStore(drafts.subscribe, () => drafts.at(place));
  const { text: typed, folder } = draft;
  const setDraft = (change: Partial<Draft>) =>
    drafts.set(place, { ...drafts.at(place), ...change });
  const gone =
    !!folder && !!folders && !folders.some((f) => f.id === folder.id);
  useFolders(connected);
  // Someone who went elsewhere meanwhile stays there.
  const here = useRef(false);
  useEffect(() => {
    here.current = true;
    return () => {
      here.current = false;
    };
  }, []);
  const { busy, error, run, setError } = useAction(name);
  // Allowed again on the laptop, as the text asked for.
  const [wasGone, setWasGone] = useState(gone);
  if (gone !== wasGone) {
    setWasGone(gone);
    if (!gone) setError("");
  }
  const last = task?.messages.at(-1);
  const tooLong = encoder.encode(typed).length > MAX_TEXT;
  const ready = connected && !unanswered && !busy && !gone && (!task || !!last);
  // Contents that the model got before, and doesn't get for a phone's message.
  const files = task?.messages.some((m) => m.role === "tool" || m.page);
  const label = task ? `Reply on ${name}` : `Ask ${name}`;
  function submit(e: FormEvent) {
    e.preventDefault();
    const text = typed.trim();
    if (!ready || !text || tooLong) return;
    void run(async () => {
      try {
        const sent = await pairedLaptop!.send(
          text,
          task && last ? [task.conversationId, last.id] : null,
          folder?.id ?? null,
        );
        if (!sent.changed) setDraft(noDraft);
        if (sent.task && here.current) onOpen(sent.task, sent.changed);
      } catch (problem) {
        if (problem !== "unanswered")
          throw aboutFolder(problem, folder?.id ?? null);
        // It is kept, and shown as unanswered instead.
        setDraft(noDraft);
      }
    });
  }
  return (
    <form className="companion-composer" onSubmit={submit}>
      <label className="visually-hidden" htmlFor="companion-message">
        {label}
      </label>
      <textarea
        id="companion-message"
        rows={2}
        placeholder={`${label}…`}
        value={typed}
        readOnly={busy}
        onChange={(e) => setDraft({ text: e.target.value })}
        onKeyDown={(e) => {
          if (
            e.key === "Enter" &&
            (e.metaKey || e.ctrlKey) &&
            !e.nativeEvent.isComposing
          )
            submit(e);
        }}
      />
      <button
        type="submit"
        className="primary"
        aria-label={busy ? "Sending…" : `Send to ${name}`}
        disabled={!ready || !typed.trim() || tooLong}
      >
        <ArrowUp size={18} aria-hidden="true" />
      </button>
      <FolderChoice
        laptop={laptop}
        chosen={folder}
        gone={gone}
        disabled={busy}
        onChoose={(folder) => {
          setError("");
          setDraft({ folder });
        }}
      />
      {/* Once is enough: an open task has little room for it. */}
      {!task && !folder && folders?.length === 0 && (
        <small>
          This phone may not ask about any folder on {name} yet. To allow one,
          open Settings → Phones there and choose “Folders” next to this phone.
        </small>
      )}
      {files && (
        <small>
          Files and pages read earlier stay on {name}, so this answer won’t use
          them.
        </small>
      )}
      <Alert
        text={
          tooLong
            ? explain("too-large", name)
            : error || (gone ? explain("folder-forbidden", name) : "")
        }
      />
    </form>
  );
}

// ----------------------------------------------------------------- One task

/** What a tool did, and what to say if it failed. */
const toolSteps = new Map([
  ["list_files", ["Listed the files", "Couldn’t list the files"]],
  ["search_files", ["Searched the files", "Couldn’t search the files"]],
  ["read_file", ["Read a file", "Couldn’t read a file"]],
  ["write_note", ["Saved a note", "No note was saved"]],
]);

function describeTool({ tool, failed, sources }: RemoteMessage, name: string) {
  const files = sources?.join(", ");
  if (tool === "read_file" && files && !failed)
    return `Read ${files} on ${name}`;
  // A newer laptop may have tools that this app doesn't know.
  const [done, not] = toolSteps.get(tool ?? "") ?? [
    tool ? `Used the tool ${tool}` : "Used a tool",
    tool ? `The tool ${tool} failed` : "A tool failed",
  ];
  return `${failed ? not : done} on ${name}${files ? `: ${files}` : ""}`;
}

const RemoteMessageItem = memo(
  function RemoteMessageItem({
    message: m,
    laptop,
    working,
  }: {
    message: RemoteMessage;
    laptop: string;
    /** This is the answer being written. */
    working: boolean;
  }) {
    if (m.role === "tool" || m.role === "host-note")
      return (
        <p className="host-note">
          {m.failed ? (
            <AlertTriangle size={12} aria-hidden="true" />
          ) : (
            <Wrench size={12} aria-hidden="true" />
          )}
          <span>
            {m.role === "host-note" ? m.text : describeTool(m, laptop)}
          </span>
        </p>
      );
    const answer = m.role === "assistant";
    // A turn that only used tools says nothing itself.
    if (!m.text && !working && !m.interrupted && !m.page) return null;
    return (
      <article className={`message ${answer ? "assistant" : "user"}`}>
        <div className="message-avatar" aria-hidden="true">
          {answer ? <Flame size={18} /> : "Y"}
        </div>
        <div className="message-body">
          <div className="message-name">
            {answer ? "Flare" : m.role === "user" ? "You" : "Message"}
            {answer && <span>ON {laptop.toUpperCase()}</span>}
          </div>
          <div className="markdown">
            <Markdown components={markdownComponents}>
              {m.text || (working ? "Thinking…" : "")}
            </Markdown>
          </div>
          {m.page && <small>With the page “{m.page.title}”</small>}
          {m.interrupted && !working && (
            <small className="interrupted">Response interrupted</small>
          )}
          {m.cutOff && (
            <p className="no-write">
              <Scissors size={12} aria-hidden="true" />
              <span>{cutOffNote}</span>
            </p>
          )}
          {m.withheld && (
            <p className="no-write">
              <FileX size={12} aria-hidden="true" />
              <span>
                Earlier files and pages weren’t used for this answer. To use
                them, ask on {laptop}.
              </span>
            </p>
          )}
          {m.unreadFile && (
            <p className="no-write">
              <FileX size={12} aria-hidden="true" />
              <span>
                No file was read for this answer, not even {m.unreadFile}.
              </span>
            </p>
          )}
        </div>
      </article>
    );
  },
  // Every update brings new objects. These are what can change.
  (prev, next) =>
    prev.laptop === next.laptop &&
    prev.working === next.working &&
    prev.message.id === next.message.id &&
    prev.message.text === next.message.text &&
    // An answer that was stopped takes them back.
    String(prev.message.sources) === String(next.message.sources) &&
    prev.message.interrupted === next.message.interrupted &&
    prev.message.failed === next.message.failed &&
    prev.message.unreadFile === next.message.unreadFile &&
    prev.message.withheld === next.message.withheld &&
    prev.message.cutOff === next.message.cutOff,
);

/** What the laptop's own card says about a note, for the user to weigh. */
function NoteFacts({
  approval,
  allFiles = false,
}: {
  approval: RemoteApproval;
  /** Name every file, because the approval covers them all. */
  allFiles?: boolean;
}) {
  return (
    <>
      {approval.unrequested && (
        <p className="approval-warning">
          <AlertTriangle size={13} aria-hidden="true" />
          <span>The last message doesn’t clearly ask for a note.</span>
        </p>
      )}
      {approval.withoutReading && (
        <p className="approval-warning">
          <AlertTriangle size={13} aria-hidden="true" />
          <span>Written without reading any file in the folder.</span>
        </p>
      )}
      {!!approval.readFiles?.length && (
        <p className="approval-source">
          Written after reading{" "}
          {fileList(approval.readFiles, allFiles ? Infinity : undefined)}.
        </p>
      )}
    </>
  );
}

function PendingApproval({
  approval,
  laptop,
  onReview,
}: {
  approval: RemoteApproval;
  laptop: LaptopView;
  onReview: (review: NoteReview) => void;
}) {
  const { name } = laptop;
  const { busy, error, run } = useAction(name);
  const here = approval.laptopOnly === null;
  const why = {
    "not-allowed": "This phone may not approve notes.",
    "replaces-file":
      "The note would replace a file, which this phone can’t show.",
    "folder-not-shared": "The folder is no longer shared.",
    "not-offered": "",
    unknown: "",
  }[approval.laptopOnly ?? "unknown"];
  const title = here ? "A note waits for you" : `Approve this on ${name}`;
  return (
    <section className="approval-card" aria-label={title}>
      <header>
        <FilePen size={16} aria-hidden="true" />
        <div>
          <strong>{title}</strong>
          <small>
            {here ? "Nothing is written until you approve it." : why}
          </small>
        </div>
      </header>
      {approval.kind === "write-note" && (
        <>
          <p className="approval-source">
            {approval.replacesFile ? "Replaces" : "Creates"} {approval.target}
          </p>
          {!here && (
            <>
              <NoteFacts approval={approval} />
              <pre>{approval.content}</pre>
            </>
          )}
        </>
      )}
      {here && (
        <div className="approval-actions">
          <button
            type="button"
            className="approve"
            disabled={busy}
            onClick={() =>
              void run(async () =>
                onReview(await pairedLaptop!.review(approval.id)),
              )
            }
          >
            Read the note
          </button>
        </div>
      )}
      {!here && laptop.canDeny.includes(approval.id) && (
        <div className="approval-actions">
          <button
            type="button"
            className="deny"
            disabled={busy}
            onClick={() =>
              void run(() => pairedLaptop!.deny(approval.id, approval.binding))
            }
          >
            Don’t create it
          </button>
        </div>
      )}
      <Alert text={error} />
      {approval.laptopOnly === "not-allowed" && (
        <SetUpApproving laptop={laptop} />
      )}
    </section>
  );
}

/** Why the laptop doesn't wait for this copy any more, if it doesn't. */
function reviewEnded(
  { approval, folder }: NoteReview,
  task: RemoteTask | null,
): string {
  if (!task) return "";
  const now = task.approvals.find((a) => a.id === approval.id);
  if (now && now.state !== "pending") return "already-decided";
  const same =
    JSON.stringify(now) === JSON.stringify(approval) && task.folder === folder;
  return same ? "" : "approval-changed";
}

/**
 * The whole note, before the user approves it. Everything here comes from the
 * copy that the host signs, not from the laptop's newest answer.
 */
function ReviewScreen({
  review,
  laptop,
  onBack,
}: {
  review: NoteReview;
  laptop: LaptopView;
  onBack: () => void;
}) {
  const { approval, folder } = review;
  const [asking, setAsking] = useState(false);
  const { busy, error, run } = useAction(review.laptop);
  // Not while deciding: the user's own answer ends it too.
  const ended = busy ? "" : reviewEnded(review, laptop.task);
  const reachable = laptop.connection === "connected" && laptop.live;
  const decide = (approve: boolean) =>
    void run(async () => {
      setAsking(approve);
      try {
        // A lost answer is shown with the task.
        await (approve
          ? pairedLaptop!.approve(review.id)
          : pairedLaptop!.deny(approval.id, approval.binding));
        onBack();
      } catch (problem) {
        // Its usual words are about a message.
        throw problem === "busy" ? "busy-deciding" : problem;
      } finally {
        setAsking(false);
      }
    });
  const facts = [
    ["File", approval.target],
    ["Folder", folder],
    ["On", review.laptop],
  ];
  return (
    <>
      <div className="companion-top">
        <button
          type="button"
          className="companion-back"
          disabled={busy}
          onClick={onBack}
        >
          <ArrowLeft size={16} aria-hidden="true" /> Back to the task
        </button>
        <ScreenTitle>Create this note?</ScreenTitle>
      </div>
      <div className="main-content">
        <div className="companion-body note-review">
          {/* First, so that they are on the screen at any text size. */}
          {review.hiddenCharacters && (
            <p className="approval-warning">
              <AlertTriangle size={13} aria-hidden="true" />
              <span>
                Some characters here can’t be seen or change the order of the
                text. It may not say what it seems to.
              </span>
            </p>
          )}
          <NoteFacts approval={approval} allFiles />
          <dl>
            {facts.map(([label, value]) => (
              <div key={label}>
                <dt>{label}</dt>
                <dd>
                  <bdi>{value}</bdi>
                </dd>
              </div>
            ))}
          </dl>
          <section aria-label="The whole note">
            {approval.content.trim() ? (
              <pre>{approval.content}</pre>
            ) : (
              <p>The note is empty.</p>
            )}
          </section>
          {/* After the note, so that its end was on the screen. */}
          {ended ? (
            <Alert text={explain(ended, review.laptop)} />
          ) : (
            <>
              {laptop.connection !== "connected" && (
                <ConnectionLine laptop={laptop} />
              )}
              <Alert text={error} />
              <p role="status">
                {asking && "Waiting for Face ID or your passcode…"}
              </p>
              <div className="approval-actions">
                <button
                  type="button"
                  className="approve"
                  disabled={busy || !reachable}
                  onClick={() => decide(true)}
                >
                  Approve
                </button>
                <button
                  type="button"
                  className="deny"
                  disabled={busy || !reachable}
                  onClick={() => decide(false)}
                >
                  Don’t create it
                </button>
              </div>
            </>
          )}
        </div>
      </div>
    </>
  );
}

function Conversation({
  task,
  laptop,
  onReview,
}: {
  task: RemoteTask;
  laptop: LaptopView;
  onReview: (review: NoteReview) => void;
}) {
  const { name } = laptop;
  const last = task.messages.at(-1);
  // By its state, not the connection: a task goes on while the phone is away,
  // and until it ends the laptop marks its answer as interrupted.
  const working = isActive(task.state);
  // Nothing is being written while an approval waits for the user.
  const paused = task.state === "waiting-for-approval" && !last?.text;
  const messages = paused
    ? task.messages.filter((m) => m !== last || m.role !== "assistant")
    : task.messages;
  return (
    <>
      {/* Not a live region: a growing answer would be read out all the time. */}
      <section
        className="messages"
        aria-label={`Conversation on ${name}`}
        aria-busy={working}
      >
        {messages.map((message, at) => (
          <RemoteMessageItem
            key={message.id}
            // The laptop leaves the mark on a step that called a tool. With the
            // tool's result after it, that step was finished.
            message={
              messages[at + 1]?.role === "tool"
                ? { ...message, interrupted: false }
                : message
            }
            laptop={name}
            working={
              working && message === last && message.role === "assistant"
            }
          />
        ))}
      </section>
      <div className="companion-body">
        {task.needsReview ? (
          <div className="companion-note">
            <p>
              Check this on {name}. It isn’t known whether the last action there
              was carried out.
            </p>
          </div>
        ) : (
          task.state === "waiting-for-approval" &&
          task.approvals
            .filter((a) => a.state === "pending")
            .map((a) => (
              <PendingApproval
                key={a.id}
                approval={a}
                laptop={laptop}
                onReview={onReview}
              />
            ))
        )}
        {task.error && !task.needsReview && (
          <p className="companion-error">{task.error}</p>
        )}
        {task.cancellation === "client-disconnected-backend-unconfirmed" && (
          <p>
            The request was closed. It isn’t confirmed that the model stopped.
          </p>
        )}
      </div>
    </>
  );
}

function notShownText({ notShown, name }: LaptopView) {
  switch (notShown) {
    case "deleted":
      return `This task isn’t on ${name} any more.`;
    case "too-long":
      return `This conversation is too long for the phone. Read it on ${name}.`;
    case "refused":
      return `${name} doesn’t show this task to the phone.`;
    default:
      return "Loading the conversation…";
  }
}

function TaskScreen({
  id,
  laptop,
  changed,
  onBack,
  onOpen,
  onReview,
}: {
  id: string;
  laptop: LaptopView;
  /** A message wasn't sent, because the user hadn't seen what is here now. */
  changed: boolean;
  onBack: () => void;
  onOpen: OpenTask;
  onReview: (review: NoteReview) => void;
}) {
  const { name } = laptop;
  const scroller = useRef<HTMLDivElement>(null);
  const task = laptop.task?.id === id ? laptop.task : null;
  const summary = task ?? laptop.tasks.find((t) => t.id === id);
  const { busy, error, run } = useAction(name);
  useFollowEnd(
    scroller,
    task ? id : null,
    task?.messages.length ?? 0,
    task?.messages.at(-1)?.text,
  );
  // A request to stop it is on its way or unsettled.
  const asked = laptop.unanswered?.task === id;
  const stoppable =
    task &&
    !task.needsReview &&
    ["queued", "running", "waiting-for-approval"].includes(task.state);
  return (
    <>
      <div className="companion-top">
        <button type="button" className="companion-back" onClick={onBack}>
          <ArrowLeft size={16} aria-hidden="true" /> Tasks on {name}
        </button>
        <ScreenTitle>{summary?.title ?? "Task"}</ScreenTitle>
        <p role="status">
          On {name}
          {summary &&
            ` · ${
              summary.state === "completed" && task?.messages.at(-1)?.cutOff
                ? "Stopped at the length limit"
                : stateNames[summary.state]
            }`}
          {summary?.folder && ` · Folder: ${summary.folder}`}
        </p>
      </div>
      <div className="main-content" ref={scroller}>
        {task ? (
          <Conversation task={task} laptop={laptop} onReview={onReview} />
        ) : (
          <p className="companion-body" role="status">
            {notShownText(laptop)}
          </p>
        )}
      </div>
      <div className="companion-bar">
        {laptop.connection !== "connected" && (
          <ConnectionLine laptop={laptop} />
        )}
        <Unanswered laptop={laptop} onOpen={onOpen} />
        <Alert
          text={error || (changed ? explain("conversation-changed", name) : "")}
        />
        {stoppable && !asked && (
          <button
            type="button"
            className="secondary"
            disabled={busy || !laptop.canStop}
            onClick={() =>
              void run(() =>
                pairedLaptop!.stop(id).catch((problem) => {
                  // The unanswered request is shown instead.
                  if (problem !== "unanswered") throw problem;
                }),
              )
            }
          >
            <Square size={14} fill="currentColor" aria-hidden="true" />
            {busy ? "Stopping…" : `Stop on ${name}`}
          </button>
        )}
        {task && !isActive(task.state) && !task.needsReview && (
          <Composer laptop={laptop} task={task} onOpen={onOpen} />
        )}
      </div>
    </>
  );
}

/** The laptop this phone is paired with: pairing, its tasks, and one of them. */
export default function Companion() {
  const { status, problem } = useSyncExternalStore(
    pairedLaptop!.subscribe,
    pairedLaptop!.getState,
  );
  const laptop = status?.laptop ?? null;
  const pairing = status?.pairing ?? null;
  const [open, setOpen] = useState<string | null>(null);
  const [changed, setChanged] = useState(false);
  const openTask: OpenTask = (task, changed = false) => {
    setOpen(task);
    setChanged(changed);
  };
  const [review, setReview] = useState<NoteReview | null>(null);
  const [returnTo, setReturnTo] = useState<string | null>(null);
  const usable = !!laptop && !pairing && !needsPairing(laptop);
  useEffect(() => {
    if (!usable) drafts.dropNames();
  }, [usable]);
  const id = laptop?.laptop;
  const task = usable && laptop.connection !== "forgotten" ? open : null;
  // Pairing, or losing the laptop, closes what was open.
  if (open && status && !task) setOpen(null);
  if (review && status && review.task !== task) setReview(null);
  useEffect(() => {
    if (!task) return;
    void pairedLaptop!.show(task).catch(() => {});
    return () => {
      void pairedLaptop!.show(null).catch(() => {});
    };
  }, [task, id]);
  // An open task has its own stream. The list has none, so it is asked for, and
  // with it what became of an unanswered request.
  const listing =
    usable &&
    (!task || laptop.unanswered?.delivery === "checking") &&
    ["connecting", "connected", "unreachable"].includes(laptop.connection);
  useEffect(() => {
    if (!listing) return;
    let timer: ReturnType<typeof setTimeout>;
    let current = true;
    async function refresh() {
      if (document.visibilityState === "visible")
        await pairedLaptop!.refresh().catch(() => {});
      if (current) timer = setTimeout(refresh, REFRESH_MS);
    }
    void refresh();
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [listing, id]);

  if (laptop && task && review?.task === task)
    return (
      <ReviewScreen
        key={review.id}
        review={review}
        laptop={laptop}
        onBack={() => {
          setReview(null);
          void pairedLaptop!.endReview().catch(() => {});
        }}
      />
    );
  if (laptop && task)
    return (
      <TaskScreen
        key={task}
        id={task}
        laptop={laptop}
        changed={changed}
        onOpen={openTask}
        onReview={setReview}
        onBack={() => {
          setReturnTo(task);
          setOpen(null);
        }}
      />
    );
  return (
    <div className="main-content">
      <div className="companion-body">
        <Alert text={problem && explain(problem)} />
        {status?.notice && <Notice notice={status.notice} />}
        {pairing ? (
          <PairingProgress progress={pairing} laptop={laptop?.name} />
        ) : laptop ? (
          <>
            <h1>
              <Laptop size={20} aria-hidden="true" /> {laptop.name}
            </h1>
            <ConnectionLine laptop={laptop} />
            <Unanswered laptop={laptop} onOpen={openTask} />
            {needsPairing(laptop) ? (
              <>
                <h2>Pair again</h2>
                <PairForm
                  laptop={laptop.name}
                  softwareKey={!!status?.softwareKey}
                />
              </>
            ) : (
              laptop.connection !== "forgotten" && (
                <>
                  <Composer laptop={laptop} onOpen={openTask} />
                  <TaskList
                    laptop={laptop}
                    returnTo={returnTo}
                    onOpen={openTask}
                  />
                </>
              )
            )}
            {!needsPairing(laptop) && laptop.connection !== "forgotten" && (
              <>
                <SetUpApproving laptop={laptop} />
                <RenewKey laptop={laptop} />
              </>
            )}
            {laptop.connection !== "removed" && <Forget name={laptop.name} />}
          </>
        ) : (
          status && (
            <>
              <h1>
                <Laptop size={20} aria-hidden="true" /> Your laptop
              </h1>
              <p>
                Follow the tasks on your laptop from here, over your own
                Tailscale network. They run there, not on this phone.
              </p>
              {status.canPair ? (
                <PairForm softwareKey={status.softwareKey} />
              ) : (
                <p role="status">{explain("no-key-store")}</p>
              )}
            </>
          )
        )}
        {status?.softwareKey && (
          <p>
            <small>
              Test app: this phone’s key is in a plain file, not in secure
              hardware.
            </small>
          </p>
        )}
        <LockTest />
      </div>
    </div>
  );
}

export type Place = "phone" | "laptop";
/** Where the work in front of the user runs. Nothing without a paired laptop's host. */
export function PlaceSwitch({
  place,
  onChange,
}: {
  place: Place;
  onChange: (place: Place) => void;
}) {
  // Only the name, so a streaming answer doesn't render the whole app again.
  const name = useSyncExternalStore(pairedLaptop!.subscribe, () => {
    const { status } = pairedLaptop!.getState();
    return status ? (status.laptop?.name ?? "my laptop") : null;
  });
  if (name === null) return null;
  return (
    <fieldset className="place-switch">
      <legend className="visually-hidden">Where work runs</legend>
      <div className="segmented">
        {(["phone", "laptop"] as const).map((value) => (
          <label key={value}>
            <input
              type="radio"
              name="place"
              value={value}
              checked={place === value}
              onChange={() => onChange(value)}
            />
            <span>On {value === "phone" ? "this phone" : name}</span>
          </label>
        ))}
      </div>
    </fieldset>
  );
}
