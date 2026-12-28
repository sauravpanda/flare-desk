import { useCallback, useEffect, useRef, useState } from "react";
import { Mail } from "lucide-react";
import { gmail, LEFT_IN_STORAGE, type GmailStatus } from "./host/gmail";

const POLL_MS = 1000;
const notConfirmed =
  "Google didn’t confirm that the access has ended. Remove Flare Desk at myaccount.google.com/connections too.";

function ClientForm({
  busy,
  onSave,
}: {
  busy: boolean;
  onSave: (id: string, secret: string) => Promise<boolean>;
}) {
  const [id, setId] = useState("");
  const [secret, setSecret] = useState("");
  const ready = !!id.trim() && !!secret.trim() && !busy;
  const save = async () => {
    if (ready && (await onSave(id, secret))) setSecret("");
  };
  // Return would save the settings form that this is in.
  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.key !== "Enter" || e.nativeEvent.isComposing) return;
    e.preventDefault();
    void save();
  };
  return (
    <>
      <p>
        You need your own Google client first. The guide in docs/gmail-setup.md
        shows how to make one. It has to be a desktop app that is marked for an
        AI-powered agent.
      </p>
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
      <button type="button" disabled={!ready} onClick={() => void save()}>
        Save client
      </button>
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
    let done = true;
    try {
      await action();
    } catch (e) {
      setError(String(e));
      done = false;
    }
    await refresh().catch((e) => setError(String(e)));
    setBusy(false);
    return done;
  };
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
      {status && !status.client && !status.account && (
        <ClientForm
          busy={busy}
          onSave={(id, secret) => run(() => gmail!.setClient(id, secret))}
        />
      )}
      {status?.client && !status.account && !signingIn && (
        <p>
          You sign in on Google’s page in your browser. Flare Desk asks to read
          your mail and to see your email address. It can’t send, change or
          delete any mail.
        </p>
      )}
      {status?.client && !status.account && !signingIn && (
        <p>
          Anyone can send you an email. What a stranger writes can mislead the
          model, so its answers can be wrong. The model has no tools while it
          reads your mail, so it can’t do anything with it.
        </p>
      )}
      {signingIn && (
        <p role="status">
          Finish signing in on Google’s page in your browser. It has to be done
          within five minutes.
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
              status.client &&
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
      {notice && <p role="status">{notice}</p>}
      {(error || status?.problem) && (
        <p className="error-text" role="alert">
          {error || status?.problem}
        </p>
      )}
    </section>
  );
}
