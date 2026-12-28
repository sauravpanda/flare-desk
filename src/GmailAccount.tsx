import { useCallback, useEffect, useRef, useState } from "react";
import { Mail } from "lucide-react";
import { gmail, LEFT_IN_STORAGE, type GmailStatus } from "./host/gmail";

const POLL_MS = 1000;
const notConfirmed =
  "Google didn’t confirm that the access has ended. Remove Flare Desk at myaccount.google.com/connections too.";

/** Said wherever the next step is signing in. */
const signInNote = (
  <p>
    You sign in on Google’s page. Flare Desk asks to read your mail and to see
    your email address. It can’t send, change or delete mail. Anyone can email
    you, and what a stranger writes can mislead the model into a wrong answer.
    It has no tools while it reads your mail, so it can’t act on it.
  </p>
);

function PasteForm({
  busy,
  onConnect,
}: {
  busy: boolean;
  onConnect: (id: string, secret: string) => void;
}) {
  const [id, setId] = useState("");
  const [secret, setSecret] = useState("");
  const ready = !!id.trim() && !!secret.trim() && !busy;
  // Return would save the settings form that this is in.
  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.key !== "Enter" || e.nativeEvent.isComposing) return;
    e.preventDefault();
    if (ready) onConnect(id, secret);
  };
  return (
    <details>
      <summary>Paste the ID and secret instead</summary>
      <label>
        Client ID
        <input
          autoComplete="off"
          spellCheck={false}
          value={id}
          onChange={(e) => setId(e.target.value)}
          onKeyDown={onKeyDown}
        />
      </label>
      <label>
        Client secret
        <input
          type="password"
          autoComplete="off"
          value={secret}
          onChange={(e) => setSecret(e.target.value)}
          onKeyDown={onKeyDown}
        />
      </label>
      <button
        type="button"
        disabled={!ready}
        onClick={() => onConnect(id, secret)}
      >
        Connect Gmail
      </button>
    </details>
  );
}

/** Shown only when the user asks for it, so that it takes no dropped file. */
function OwnClient({ children }: { children: React.ReactNode }) {
  const [open, setOpen] = useState(false);
  return (
    <details onToggle={(e) => setOpen(e.currentTarget.open)}>
      <summary>Use your own Google client instead</summary>
      {open && children}
    </details>
  );
}

/** Makes the user's own Google client and hands it to the host. */
function Setup({
  busy,
  onOpen,
  onChoose,
  onDrop,
  onPaste,
}: {
  busy: boolean;
  onOpen: () => void;
  onChoose: () => void;
  onDrop: () => void;
  onPaste: (id: string, secret: string) => void;
}) {
  const [over, setOver] = useState(false);
  const drop = useRef(onDrop);
  useEffect(() => {
    drop.current = busy ? () => {} : onDrop;
  });
  useEffect(() => gmail!.onDrop(setOver, () => drop.current()), []);
  return (
    <>
      <p>
        Google asks you to make a small project of your own first. It is free,
        and only your account can use it.
      </p>
      <ol className="gmail-steps">
        <li>
          <strong>Make a client at Google</strong>
          <p>
            Sign in with the account whose mail you want to read, and check
            these three:
          </p>
          <dl>
            <dt>Project</dt>
            <dd>Create a new project</dd>
            <dt>Application type</dt>
            <dd>Desktop app</dd>
            <dt>Use this client for an AI-powered agent</dt>
            <dd>Selected</dd>
          </dl>
          <p>
            At the end choose <b>Download JSON</b>. Google offers it only once.
          </p>
          <button type="button" disabled={busy} onClick={onOpen}>
            Open Google’s setup page
          </button>
        </li>
        <li>
          <strong>Choose the file and sign in</strong>
          {signInNote}
          <div className={over ? "gmail-drop over" : "gmail-drop"}>
            <button type="button" disabled={busy} onClick={onChoose}>
              Choose file…
            </button>
            <span>or drop it here</span>
          </div>
          <PasteForm busy={busy} onConnect={onPaste} />
        </li>
      </ol>
    </>
  );
}

/**
 * Settings' connection to the user's Gmail. Shows nothing in an app that
 * doesn't have it.
 */
export default function GmailAccount() {
  const [status, setStatus] = useState<GmailStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [asking, setAsking] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [fromFile, setFromFile] = useState(false);
  const asked = useRef(0);

  const refresh = useCallback(async () => {
    const turn = ++asked.current;
    const next = await gmail!.status();
    // An answer that was overtaken by a newer one is out of date.
    if (turn === asked.current) setStatus(next);
  }, []);
  useEffect(() => {
    refresh().catch((e) => {
      // Tauri says this in builds without the command. Anything else is a
      // real problem, such as a locked Keychain.
      if (!/not found/i.test(String(e))) setError(String(e));
    });
  }, [refresh]);
  const signingIn = !!status?.signingIn;
  useEffect(() => {
    if (!signingIn) return;
    const timer = setInterval(
      () => void refresh().catch((e) => setError(String(e))),
      POLL_MS,
    );
    return () => clearInterval(timer);
  }, [signingIn, refresh]);

  const run = async (action: () => Promise<void>) => {
    setBusy(true);
    setError("");
    setNotice("");
    try {
      await action();
    } catch (e) {
      setError(String(e));
    }
    await refresh().catch((e) => setError(String(e)));
    setBusy(false);
  };
  /** Hands the client over and goes straight on to the sign-in. */
  const connect = (give: () => Promise<boolean>) =>
    void run(async () => {
      if (!(await give())) return;
      await gmail!.signIn();
    });
  const connectFile = (give: () => Promise<boolean>) =>
    connect(async () => {
      const given = await give();
      setFromFile(given);
      return given;
    });
  const disconnect = () =>
    run(async () => {
      const { revoked, deleted, cleared, compacted } =
        await gmail!.disconnect();
      setAsking(false);
      // What is left of a key that wasn't deleted is in the status.
      const gone = revoked
        ? "Gmail is disconnected. Google ended the access."
        : `Gmail is disconnected here, but ${notConfirmed}`;
      const kept =
        "Answers from your mail couldn’t be removed yet. Free some space on your disk if it is full. Flare Desk tries again before your next question about mail, and when it next opens. You can also delete those conversations yourself.";
      const left = cleared
        ? !compacted && `Answers from your mail are removed. ${LEFT_IN_STORAGE}`
        : kept;
      setNotice([deleted && gone, left].filter(Boolean).join(" "));
    });

  const hasClient = !!status && (status.client || status.builtIn);
  const setup = (
    <Setup
      busy={busy}
      onOpen={() => void run(() => gmail!.openSetup())}
      onChoose={() => connectFile(() => gmail!.chooseClient())}
      onDrop={() => connectFile(() => gmail!.dropClient())}
      onPaste={(id, secret) =>
        connect(async () => {
          await gmail!.setClient(id, secret);
          return true;
        })
      }
    />
  );
  if (!status && !error) return null;
  return (
    <section className="gmail-account" aria-labelledby="gmail-title">
      <h3 id="gmail-title">Gmail (developer preview)</h3>
      {status?.account && (
        <div className="gmail-connected">
          <Mail size={14} aria-hidden="true" />
          <div>
            <strong>{status.account}</strong>
            <small>
              {status.leftover
                ? "Not disconnected completely."
                : status.expired
                  ? "Your sign-in doesn’t work any more."
                  : "Connected. Flare Desk can read this mail and see its address, and nothing else."}
            </small>
          </div>
        </div>
      )}
      {status?.leftover && (
        <p className="error-text" role="alert">
          Flare Desk doesn’t use this mail any more, but it couldn’t delete the
          key from your Mac’s Keychain.{" "}
          {status.leftover.revoked
            ? "Google ended the access, so the key no longer works."
            : notConfirmed}
        </p>
      )}
      {status && !hasClient && !status.account && setup}
      {hasClient && !status.account && !signingIn && signInNote}
      {signingIn && (
        <p role="status">
          Finish signing in on Google’s page in your browser. It has to be done
          within five minutes.
        </p>
      )}
      {fromFile && status?.client && (
        <p>
          The file still holds your client’s secret. Flare Desk doesn’t need it
          any more, so you can delete it and empty the Trash.
        </p>
      )}
      {asking ? (
        <div className="gmail-actions">
          <p>
            Flare Desk asks Google to end its access, and deletes its key from
            this Mac. Every answer that used your mail is removed too, with all
            later answers in the same conversation. Your own messages stay.
            Copies in your backups are not removed.
          </p>
          <button
            type="button"
            disabled={busy}
            onClick={() => void disconnect()}
          >
            {busy ? "Disconnecting…" : "Disconnect"}
          </button>
          {/* So that pressing Return twice changes nothing. */}
          <button type="button" autoFocus onClick={() => setAsking(false)}>
            Keep it
          </button>
        </div>
      ) : (
        status && (
          <div className="gmail-actions">
            {signingIn ? (
              <button
                type="button"
                disabled={busy}
                onClick={() => void run(() => gmail!.cancel())}
              >
                Cancel sign-in
              </button>
            ) : (
              hasClient &&
              !status.leftover &&
              (!status.account || status.expired) && (
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void run(() => gmail!.signIn())}
                >
                  {status.account ? "Sign in again" : "Connect Gmail"}
                </button>
              )
            )}
            {status.account && !signingIn && (
              <button
                type="button"
                disabled={busy}
                onClick={() =>
                  status.leftover ? void disconnect() : setAsking(true)
                }
              >
                {status.leftover ? "Delete the key" : "Disconnect…"}
              </button>
            )}
            {status.client && !status.account && !signingIn && (
              <button
                type="button"
                disabled={busy}
                onClick={() => void run(() => gmail!.removeClient())}
              >
                Remove client
              </button>
            )}
          </div>
        )
      )}
      {status?.builtIn && !status.client && !status.account && !signingIn && (
        <OwnClient>{setup}</OwnClient>
      )}
      {notice && <p role="status">{notice}</p>}
      {(error || status?.problem) && (
        <p className="error-text" role="alert">
          {error || status?.problem}
        </p>
      )}
    </section>
  );
}
