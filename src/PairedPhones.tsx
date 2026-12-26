import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type KeyboardEvent,
} from "react";
import { Copy, Smartphone } from "lucide-react";
import {
  pairedPhones,
  type PairedPhone,
  type PairingCode,
  type PairingProgress,
  type PhoneFolder,
  type PhoneSetup,
  type PhoneStatus,
} from "./host/companion";

const POLL_MS = 1000;
const date = (ms: number) =>
  new Date(ms).toLocaleString([], { dateStyle: "medium", timeStyle: "short" });

/** This section sits in the Settings form, which Return would submit. */
function onReturn(action: () => void) {
  return (e: KeyboardEvent) => {
    if (e.key !== "Enter") return;
    e.preventDefault();
    action();
  };
}

function CopyButton({ text, label }: { text: string; label: string }) {
  const [result, setResult] = useState("");
  async function copy() {
    try {
      await navigator.clipboard.writeText(text);
      setResult("Copied.");
    } catch {
      setResult("Couldn’t copy. Select the text instead.");
    }
  }
  return (
    <>
      <button type="button" aria-label={label} onClick={() => void copy()}>
        <Copy size={14} aria-hidden="true" /> Copy
      </button>
      <span role="status">{result}</span>
    </>
  );
}

function Command({ text, label }: { text: string; label: string }) {
  return (
    <div className="phones-command">
      <code>{text}</code>
      <CopyButton text={text} label={label} />
    </div>
  );
}

type Run = (name: string, action: () => Promise<void>) => Promise<boolean>;
type Controls = { busy: string | null; run: Run };

function SetupSteps({
  busy,
  run,
  previous,
}: Controls & {
  /** The address used before, which is probably still the right one. */
  previous: string;
}) {
  const [setup, setSetup] = useState<PhoneSetup | null>(null);
  const [address, setAddress] = useState(previous);
  if (!setup)
    return (
      <>
        <p>
          Follow this laptop’s tasks from your phone, over your own Tailscale
          network. You need Tailscale on both. Nothing listens until you turn it
          on.
        </p>
        <button
          type="button"
          disabled={busy !== null}
          onClick={() =>
            void run("setup", async () => setSetup(await pairedPhones!.setup()))
          }
        >
          Set up phone access
        </button>
      </>
    );
  const turnOn = () => {
    if (busy !== null || !address.trim()) return;
    void run("on", () => pairedPhones!.turnOn(setup.port, address));
  };
  return (
    <ol className="phones-steps">
      <li>
        <p>Run this command in a terminal on this laptop:</p>
        <Command text={setup.command} label="Copy the setup command" />
        {setup.moved && (
          <p>
            Another app uses the usual port, so this command has a different
            one.
          </p>
        )}
        <p>
          If Tailscale asks to turn on HTTPS, note that this lists the laptop’s
          Tailscale name in a public log of certificates, for good.
        </p>
      </li>
      <li>
        <label>
          Paste the address it prints
          <input
            value={address}
            placeholder="https://studio.example.ts.net:7443"
            spellCheck={false}
            autoCapitalize="off"
            autoCorrect="off"
            onChange={(e) => setAddress(e.target.value)}
            onKeyDown={onReturn(turnOn)}
          />
        </label>
      </li>
      <li>
        <button
          type="button"
          disabled={busy !== null || !address.trim()}
          onClick={turnOn}
        >
          {busy === "on" ? "Turning on…" : "Turn on phone access"}
        </button>
      </li>
    </ol>
  );
}

const countdown = (seconds: number) =>
  `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;

function Pairing({
  code,
  progress,
  onAgain,
  onClose,
}: {
  code: PairingCode;
  /** Null once the host has forgotten this pairing. */
  progress: PairingProgress | null;
  onAgain: () => void;
  onClose: () => void;
}) {
  const waiting = progress?.state === "waiting";
  const outcome = {
    waiting: progress?.asking
      ? "A phone used the code. Answer the question on this laptop."
      : "Scan this with Flare Desk on your phone.",
    allowed: "The phone is paired.",
    refused: "The phone was not paired.",
    expired: "The code has expired.",
    unknown: "The pairing has ended.",
  }[progress?.state ?? "unknown"];
  return (
    <div className="phones-pairing">
      <p role="status">{outcome}</p>
      {waiting && !progress.asking && (
        <>
          {/* Scanners need dark on light, in the dark theme too. */}
          <svg
            role="img"
            aria-label="Pairing code"
            viewBox={`-4 -4 ${code.size + 8} ${code.size + 8}`}
            shapeRendering="crispEdges"
          >
            <rect
              x={-4}
              y={-4}
              width={code.size + 8}
              height={code.size + 8}
              fill="#fff"
            />
            <path d={code.path} fill="#000" />
          </svg>
          <p>
            Show it to nobody else. Your phone can also take it as text:{" "}
            <CopyButton text={code.text} label="Copy the pairing code" />
          </p>
        </>
      )}
      {waiting && <p>Time left: {countdown(progress.secondsLeft)}</p>}
      <div className="phones-actions">
        {!waiting && progress?.state !== "allowed" && (
          <button type="button" onClick={onAgain}>
            Make a new code
          </button>
        )}
        <button type="button" onClick={onClose}>
          {waiting ? "Cancel pairing" : "Done"}
        </button>
      </div>
    </div>
  );
}

/** Which folders one phone may ask about. The laptop's own dialog allows one. */
function Folders({
  phone,
  folders,
  busy,
  run,
  onClose,
}: Controls & {
  phone: PairedPhone;
  folders: PhoneFolder[];
  onClose: () => void;
}) {
  const allowed = new Set(phone.folders.map((folder) => folder.id));
  return (
    <div className="phones-folders">
      <p>
        {phone.name} can ask about the folders you allow here. It can’t change
        them.
        {folders.length === 0 &&
          " Share a folder in a conversation first. Your home folder and hidden folders can’t be used from a phone."}
      </p>
      {folders.length > 0 && (
        <ul aria-label={`Folders for ${phone.name}`}>
          {folders.map(({ id, label, path }) => (
            <li key={id}>
              <span title={path}>{label}</span>
              {allowed.has(id) ? (
                <button
                  type="button"
                  aria-label={`Stop ${phone.name} from asking about ${label}`}
                  disabled={busy !== null}
                  onClick={() =>
                    void run("folder", () =>
                      pairedPhones!.stopFolder(phone.id, id),
                    )
                  }
                >
                  Stop
                </button>
              ) : (
                <button
                  type="button"
                  aria-label={`Allow ${label} for ${phone.name}`}
                  disabled={busy !== null}
                  onClick={() =>
                    void run("folder", () =>
                      pairedPhones!.askFolder(phone.id, id),
                    )
                  }
                >
                  Allow…
                </button>
              )}
            </li>
          ))}
        </ul>
      )}
      <button type="button" onClick={onClose}>
        Done
      </button>
    </div>
  );
}

function Phone({
  phone,
  folders,
  last,
  busy,
  run,
}: Controls & {
  phone: PairedPhone;
  folders: PhoneFolder[];
  last: boolean;
}) {
  const [mode, setMode] = useState<"rename" | "remove" | "folders" | null>(
    null,
  );
  const [name, setName] = useState(phone.name);
  const rename = () => {
    if (busy !== null || !name.trim()) return;
    void run("rename", () => pairedPhones!.rename(phone.id, name)).then(
      (ok) => ok && setMode(null),
    );
  };
  return (
    <li>
      <Smartphone size={14} aria-hidden="true" />
      <div>
        <strong>{phone.name}</strong>
        <small>{phone.login}</small>
        <small>
          {phone.lastSeen
            ? `Last seen ${date(phone.lastSeen)}`
            : "Not seen since pairing"}
          {phone.mayApprove && " · May approve notes"}
          {phone.asksToApprove && " · Asks to approve notes"}
        </small>
        {phone.folders.length > 0 && (
          <small>
            May ask about: {phone.folders.map((f) => f.label).join(", ")}
          </small>
        )}
        {phone.requestEnded && (
          <small>
            Its request to approve notes has ended, for example because the
            phone’s key was renewed. Dismiss it and start again on the phone.
          </small>
        )}
        {(phone.asksToApprove || phone.requestEnded) && (
          <small>
            If you didn’t start this on the phone, remove it and pair it again.
          </small>
        )}
      </div>
      {mode === null && (
        <div className="phones-actions">
          {/* The laptop's own dialog shows the numbers and takes the answer. */}
          {phone.asksToApprove && (
            <button
              type="button"
              aria-label={`Compare the numbers with ${phone.name}`}
              disabled={busy !== null}
              onClick={() =>
                void run("approving", () =>
                  pairedPhones!.askApproving(phone.id),
                )
              }
            >
              Compare numbers…
            </button>
          )}
          {phone.requestEnded && (
            <button
              type="button"
              aria-label={`Dismiss the request from ${phone.name}`}
              disabled={busy !== null}
              onClick={() =>
                void run("approving", () =>
                  pairedPhones!.dismissRequest(phone.id),
                )
              }
            >
              Dismiss
            </button>
          )}
          {phone.mayApprove && (
            <button
              type="button"
              aria-label={`Stop ${phone.name} from approving notes`}
              disabled={busy !== null}
              onClick={() =>
                void run("approving", () =>
                  pairedPhones!.stopApproving(phone.id),
                )
              }
            >
              Stop approving
            </button>
          )}
          <button
            type="button"
            aria-label={`Folders for ${phone.name}`}
            onClick={() => setMode("folders")}
          >
            Folders
          </button>
          <button
            type="button"
            aria-label={`Rename ${phone.name}`}
            onClick={() => {
              setName(phone.name);
              setMode("rename");
            }}
          >
            Rename
          </button>
          <button
            type="button"
            aria-label={`Remove ${phone.name}`}
            onClick={() => setMode("remove")}
          >
            Remove
          </button>
        </div>
      )}
      {mode === "folders" && (
        <Folders
          phone={phone}
          folders={folders}
          busy={busy}
          run={run}
          onClose={() => setMode(null)}
        />
      )}
      {mode === "rename" && (
        <div className="phones-row">
          <input
            autoFocus
            aria-label={`New name for ${phone.name}`}
            maxLength={64}
            value={name}
            onChange={(e) => setName(e.target.value)}
            onKeyDown={onReturn(rename)}
          />
          <button
            type="button"
            disabled={busy !== null || !name.trim()}
            onClick={rename}
          >
            Save name
          </button>
          <button type="button" onClick={() => setMode(null)}>
            Cancel
          </button>
        </div>
      )}
      {mode === "remove" && (
        <div className="phones-row">
          <p>
            {phone.name} loses access at once and has to pair again to return.
            Tasks keep running.
            {last && " It’s the last phone, so phone access turns off too."}
          </p>
          <button
            type="button"
            autoFocus
            disabled={busy !== null}
            onClick={() =>
              void run("remove", () => pairedPhones!.remove(phone.id))
            }
          >
            Remove phone
          </button>
          <button type="button" onClick={() => setMode(null)}>
            Keep it
          </button>
        </div>
      )}
    </li>
  );
}

function Reset({ busy, run }: Controls) {
  const [asking, setAsking] = useState(false);
  const reset = async () => {
    if (await run("reset", () => pairedPhones!.reset())) setAsking(false);
  };
  return (
    <details>
      <summary>Reset phone access</summary>
      <p>
        Use this if someone may have a copy of this laptop’s data, if you
        restored it from a backup, or if its key is missing.
      </p>
      {asking ? (
        <div className="phones-row">
          <p>
            This removes every phone and turns phone access off. Each phone has
            to pair again.
          </p>
          <button
            type="button"
            disabled={busy !== null}
            onClick={() => void reset()}
          >
            Remove all and reset
          </button>
          {/* So that pressing Return twice removes nothing. */}
          <button type="button" autoFocus onClick={() => setAsking(false)}>
            Keep phones
          </button>
        </div>
      ) : (
        <button type="button" onClick={() => setAsking(true)}>
          Reset…
        </button>
      )}
    </details>
  );
}

/**
 * Settings' list of phones that may follow this laptop's tasks. Shows nothing
 * in an app without phone access.
 */
export default function PairedPhones() {
  const [status, setStatus] = useState<PhoneStatus | null>(null);
  const [code, setCode] = useState<PairingCode | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState("");
  /** The latest pairing the host told of. Until then, a new code isn't over. */
  const [known, setKnown] = useState<string | null>(null);
  /** The status below is an old one, because the last question for it failed. */
  const [stale, setStale] = useState(false);
  const pairing = useRef(false);
  const closed = useRef(false);
  const asked = useRef(0);
  const shown = useRef(0);

  const refresh = useCallback(async () => {
    const turn = ++asked.current;
    const next = await pairedPhones!.status();
    // An answer that was overtaken by a newer one is out of date.
    if (turn < shown.current) return next;
    shown.current = turn;
    setStatus(next);
    setStale(false);
    if (next?.pairing) setKnown(next.pairing.id);
    return next;
  }, []);
  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    let over = false;
    let available = false;
    closed.current = false;
    const poll = async () => {
      try {
        available = (await refresh()) !== null;
      } catch {
        // Release builds don't have the command, so it never worked there and
        // there is nothing to show. If it did work, it may again.
        if (!over) setStale(available);
      }
      if (available && !over) timer = setTimeout(() => void poll(), POLL_MS);
    };
    void poll();
    return () => {
      over = true;
      closed.current = true;
      clearTimeout(timer);
      // Closing this screen ends a pairing that still waits.
      if (pairing.current) void pairedPhones!.endPairing().catch(() => {});
      pairing.current = false;
    };
  }, [refresh]);

  const run: Run = async (name, action) => {
    setBusy(name);
    setError("");
    try {
      await action();
      await refresh();
      return true;
    } catch (e) {
      setError(String(e));
      return false;
    } finally {
      setBusy(null);
    }
  };
  const pair = () =>
    void run("pair", async () => {
      pairing.current = true;
      const next = await pairedPhones!.pair();
      // Closing the screen couldn't end this one, which didn't exist yet.
      if (closed.current) await pairedPhones!.endPairing();
      else setCode(next);
    });
  const closePairing = () => {
    pairing.current = false;
    setCode(null);
    void run("end", () => pairedPhones!.endPairing());
  };

  // With access off, the host has forgotten the code.
  const enabled = status?.enabled;
  useEffect(() => {
    if (enabled) return;
    pairing.current = false;
    setCode(null);
  }, [enabled]);

  if (!status) return null;
  const phones = status.phones.filter((p) => !p.revokedAt);
  const removed = status.phones.filter((p) => p.revokedAt);
  const progress = status.pairing?.id === code?.id ? status.pairing : null;
  return (
    <section className="phones" aria-labelledby="phones-title">
      <h3 id="phones-title">Phones (developer preview)</h3>
      {stale && (
        <p className="error-text" role="alert">
          This couldn’t be refreshed and may be out of date. Trying again.
        </p>
      )}
      {!status.enabled && (
        <>
          {status.address && (
            <div className="phones-off">
              <p>
                Phone access is off. Tailscale may still publish the address. To
                stop that too, run:
              </p>
              <Command text={status.offCommand} label="Copy the off command" />
            </div>
          )}
          <SetupSteps busy={busy} run={run} previous={status.address ?? ""} />
        </>
      )}
      {status.enabled && !status.listening && (
        <p className="error-text" role="alert">
          Phones can’t connect. {status.problem ?? "Phone access stopped."}
        </p>
      )}
      {status.enabled && status.listening && (
        <p>Phones can connect at {status.address}.</p>
      )}
      {phones.length > 0 && (
        <ul aria-label="Paired phones">
          {phones.map((phone) => (
            <Phone
              key={phone.id}
              phone={phone}
              folders={status.folders}
              last={phones.length === 1 && status.pairing?.state !== "waiting"}
              busy={busy}
              run={run}
            />
          ))}
        </ul>
      )}
      {status.enabled && code && known === code.id && (
        <Pairing
          code={code}
          progress={progress}
          onAgain={pair}
          onClose={closePairing}
        />
      )}
      {status.enabled && !code && (
        <div className="phones-actions">
          {status.listening ? (
            <button type="button" disabled={busy !== null} onClick={pair}>
              Pair a phone
            </button>
          ) : (
            <button
              type="button"
              disabled={busy !== null}
              onClick={() => void run("retry", () => pairedPhones!.retry())}
            >
              Try again
            </button>
          )}
          <button
            type="button"
            disabled={busy !== null}
            onClick={() => void run("off", () => pairedPhones!.turnOff())}
          >
            Turn off phone access
          </button>
        </div>
      )}
      {removed.length > 0 && (
        <details>
          <summary>Removed</summary>
          <ul aria-label="Removed phones">
            {removed.map((phone) => (
              <li key={phone.id}>
                <Smartphone size={14} aria-hidden="true" />
                <div>
                  <strong>{phone.name}</strong>
                  <small>Removed {date(phone.revokedAt!)}</small>
                </div>
              </li>
            ))}
          </ul>
        </details>
      )}
      {status.address && <Reset busy={busy} run={run} />}
      {error && (
        <p className="error-text" role="alert">
          {error}
        </p>
      )}
    </section>
  );
}
