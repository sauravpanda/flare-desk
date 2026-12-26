import {
  useEffect,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";
import {
  ArrowLeft,
  Check,
  CloudOff,
  Flame,
  HardDrive,
  KeyRound,
  Lock,
  Pause,
  Play,
  RotateCw,
  Wifi,
} from "lucide-react";
import {
  activate,
  enoughSpace,
  entryStatus,
  formatBytes,
  formatEta,
  fraction,
  isLargeDownload,
  modelBytes,
  modelStore,
  networkHint,
  partlyDownloaded,
  useModels,
  type ModelEntry,
} from "./models";
import { mobileOS } from "./NativeModel";
import type { Settings } from "./types";

type Step = "welcome" | "choose" | "download" | "ready";
const steps: Step[] = ["welcome", "choose", "download", "ready"];

export const sayHi = "Hi Flare! What can you help me with?";

/**
 * First-run setup for on-device chat: explains where Flare runs, picks a
 * curated model, downloads it (in the Rust host) and loads it.
 */
export default function Onboarding({
  settings,
  isPhone,
  onSkip,
  onFinish,
}: {
  settings: Settings;
  isPhone: boolean;
  /** Leave setup for Settings, where advanced options live. */
  onSkip: () => void;
  /** Setup is done; `prompt` is sent as the first message when present. */
  onFinish: (prompt?: string) => void;
}) {
  const { view, error, setError } = useModels();
  const [step, setStep] = useState<Step>("welcome");
  const [chosenId, setChosenId] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  // Bumped by each Download/Try again tap, so a failed load can be retried.
  const [attempt, setAttempt] = useState(0);
  const heading = useRef<HTMLHeadingElement>(null);
  const models = view?.models ?? [];
  const chosen =
    models.find((m) => m.id === chosenId) ??
    models.find((m) => partlyDownloaded(m) > 0) ??
    models.find((m) => m.recommended) ??
    models[0];
  const status = chosen ? entryStatus(chosen) : "available";

  // Move focus to each new screen's heading so screen readers announce it.
  useEffect(() => {
    heading.current?.focus({ preventScroll: true });
  }, [step]);

  // A download that finished (here, or before the app was reopened) is
  // loaded into the engine, then setup moves on to the last screen.
  useEffect(() => {
    if (step !== "download" || status !== "installed" || !chosen || loading)
      return;
    setLoading(true);
    setError("");
    activate(chosen, settings)
      .then(() => setStep("ready"))
      .catch((e) => setError(String(e)))
      .finally(() => setLoading(false));
    // `settings` changes as a result of activating; don't restart on it.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [step, status, chosen?.id, attempt]);

  async function startDownload(entry: ModelEntry) {
    setError("");
    // The one being downloaded stays chosen once it is no longer partial.
    setChosenId(entry.id);
    setStep("download");
    setAttempt((n) => n + 1);
    if (entryStatus(entry) === "installed") return;
    try {
      if (entryStatus(entry) === "damaged") await modelStore?.repair(entry.id);
      else await modelStore?.download(entry.id);
    } catch (e) {
      setError(String(e));
    }
  }

  const index = steps.indexOf(step);
  return (
    <div
      className={`onboarding ${isPhone ? "onboarding-phone" : ""}`}
      role="dialog"
      aria-modal="true"
      aria-labelledby="onboarding-title"
    >
      <div className="onboarding-panel">
        <div className="onboarding-top">
          {step === "choose" ||
          (step === "download" &&
            status !== "downloading" &&
            status !== "verifying" &&
            !loading) ? (
            <button
              className="onboarding-back"
              aria-label="Back"
              onClick={() => setStep(step === "choose" ? "welcome" : "choose")}
            >
              <ArrowLeft size={20} />
            </button>
          ) : (
            <span className="onboarding-back" aria-hidden="true" />
          )}
          <ol
            className="onboarding-steps"
            aria-label={`Step ${index + 1} of ${steps.length}`}
          >
            {steps.map((s, i) => (
              <li
                key={s}
                className={i <= index ? "reached" : undefined}
                aria-hidden="true"
              />
            ))}
          </ol>
          {step !== "ready" ? (
            <button className="onboarding-skip" onClick={onSkip}>
              Skip to Settings
            </button>
          ) : (
            <span className="onboarding-skip" aria-hidden="true" />
          )}
        </div>
        <div className="onboarding-screen" key={step}>
          {step === "welcome" && (
            <Screen
              heading={heading}
              symbol={<Symbol />}
              title={
                isPhone
                  ? "Your own AI, on this phone."
                  : "Your own AI, on this computer."
              }
              intro="Flare runs a language model right here on your device. What you write stays with you."
              action={
                <button
                  className="onboarding-primary"
                  onClick={() => setStep("choose")}
                >
                  Get started
                </button>
              }
            >
              <ul className="onboarding-facts">
                <li>
                  <Lock size={18} />
                  <span>
                    <strong>Private by design</strong>
                    Conversations never leave this device.
                  </span>
                </li>
                <li>
                  <CloudOff size={18} />
                  <span>
                    <strong>Works offline</strong>
                    After a one-time model download, no connection needed.
                  </span>
                </li>
                <li>
                  <KeyRound size={18} />
                  <span>
                    <strong>No account</strong>
                    Nothing to sign up for, and no tracking.
                  </span>
                </li>
              </ul>
            </Screen>
          )}
          {step === "choose" && (
            <Screen
              heading={heading}
              title="Pick a model"
              intro="Flare downloads it once and keeps it on this device. You can delete it any time in Settings."
              action={
                chosen && view ? (
                  <button
                    className="onboarding-primary"
                    disabled={!enoughSpace(chosen, view)}
                    onClick={() => void startDownload(chosen)}
                  >
                    {status === "installed"
                      ? `Use ${chosen.name}`
                      : status === "paused" || status === "failed"
                        ? "Resume download"
                        : status === "damaged"
                          ? `Download ${chosen.name} again`
                          : `Download ${formatBytes(modelBytes(chosen))}`}
                  </button>
                ) : null
              }
            >
              {!view && !error && (
                <p className="onboarding-note" role="status">
                  Loading models…
                </p>
              )}
              <div
                className="model-cards"
                role="radiogroup"
                aria-label="Models"
              >
                {models.map((m) => (
                  <label key={m.id} className="model-card">
                    <input
                      type="radio"
                      name="model"
                      checked={chosen?.id === m.id}
                      onChange={() => setChosenId(m.id)}
                    />
                    <span className="model-card-head">
                      <strong>{m.name}</strong>
                      {m.label && (
                        <span className="model-label">{m.label}</span>
                      )}
                      {m.recommended && (
                        <span className="model-badge">Recommended</span>
                      )}
                      <span className="model-size">
                        {formatBytes(modelBytes(m))}
                      </span>
                    </span>
                    <span className="model-summary">{m.summary}</span>
                    {m.tradeoff && (
                      <span className="model-tradeoff">{m.tradeoff}</span>
                    )}
                    <span className="model-tags">
                      {m.goodFor.map((g) => (
                        <span key={g}>{g}</span>
                      ))}
                    </span>
                    {entryStatus(m) === "installed" && (
                      <span className="model-state">
                        <Check size={14} /> On this device
                      </span>
                    )}
                    {partlyDownloaded(m) > 0 && (
                      <span className="model-state">
                        <Pause size={14} /> {formatBytes(partlyDownloaded(m))}{" "}
                        already downloaded
                      </span>
                    )}
                  </label>
                ))}
              </div>
              {chosen && view && (
                <div className="onboarding-hints">
                  <p
                    className={
                      isLargeDownload(chosen) ? "onboarding-caution" : undefined
                    }
                  >
                    <Wifi size={16} />
                    <span>{networkHint(chosen)}</span>
                  </p>
                  {view.freeBytes !== null && (
                    <p
                      className={
                        enoughSpace(chosen, view)
                          ? undefined
                          : "onboarding-warning"
                      }
                    >
                      <HardDrive size={16} />
                      <span>
                        {enoughSpace(chosen, view)
                          ? `Needs ${formatBytes(modelBytes(chosen))} of the ${formatBytes(view.freeBytes)} free on this device.`
                          : `Needs ${formatBytes(modelBytes(chosen))}, and only ${formatBytes(view.freeBytes)} is free. Free up some space first.`}
                      </span>
                    </p>
                  )}
                </div>
              )}
            </Screen>
          )}
          {step === "download" && chosen && (
            <DownloadScreen
              heading={heading}
              entry={chosen}
              loading={loading}
              error={error}
              onRetry={() => void startDownload(chosen)}
              onCancel={() => {
                setError("");
                void modelStore
                  ?.cancel(chosen.id)
                  .then(() => setStep("choose"))
                  .catch((e) => setError(String(e)));
              }}
            />
          )}
          {step === "ready" && chosen && (
            <Screen
              heading={heading}
              symbol={<Symbol done />}
              title="Flare is ready."
              intro={`${chosen.name} now runs on this device. Say hello, or ask anything.`}
              action={
                <button
                  className="onboarding-primary"
                  onClick={() => onFinish(sayHi)}
                >
                  Say hi
                </button>
              }
              secondary={
                <button className="onboarding-text" onClick={() => onFinish()}>
                  Start with an empty chat
                </button>
              }
            >
              <p className="onboarding-chip" aria-hidden="true">
                “{sayHi}”
              </p>
            </Screen>
          )}
          {error && step !== "download" && (
            <p role="alert" className="onboarding-error">
              {error}
            </p>
          )}
        </div>
      </div>
    </div>
  );
}

function Screen({
  heading,
  symbol,
  title,
  intro,
  action,
  secondary,
  children,
}: {
  heading: RefObject<HTMLHeadingElement | null>;
  symbol?: ReactNode;
  title: string;
  intro: string;
  action: ReactNode;
  secondary?: ReactNode;
  children?: ReactNode;
}) {
  return (
    <>
      <div className="onboarding-body">
        {symbol}
        <h1 id="onboarding-title" ref={heading} tabIndex={-1}>
          {title}
        </h1>
        <p className="onboarding-intro">{intro}</p>
        {children}
      </div>
      <div className="onboarding-actions">
        {action}
        {secondary}
      </div>
    </>
  );
}

function Symbol({ done = false }: { done?: boolean }) {
  return (
    <div
      className={`onboarding-symbol ${done ? "done" : ""}`}
      aria-hidden="true"
    >
      <Flame size={34} strokeWidth={1.3} />
      <span className="spark spark-one" />
      <span className="spark spark-two" />
    </div>
  );
}

/** The flame tile inside a ring that fills as the model arrives. */
export function ProgressRing({
  value,
  size = 168,
}: {
  value: number;
  size?: number;
}) {
  const stroke = 5;
  const r = (size - stroke) / 2;
  const c = 2 * Math.PI * r;
  return (
    <div className="progress-ring" style={{ width: size, height: size }}>
      <svg
        width={size}
        height={size}
        viewBox={`0 0 ${size} ${size}`}
        aria-hidden="true"
      >
        <circle
          className="ring-track"
          cx={size / 2}
          cy={size / 2}
          r={r}
          strokeWidth={stroke}
        />
        <circle
          className="ring-fill"
          cx={size / 2}
          cy={size / 2}
          r={r}
          strokeWidth={stroke}
          strokeDasharray={c}
          strokeDashoffset={c * (1 - value)}
          transform={`rotate(-90 ${size / 2} ${size / 2})`}
        />
      </svg>
      <Symbol />
    </div>
  );
}

function DownloadScreen({
  heading,
  entry,
  loading,
  error,
  onRetry,
  onCancel,
}: {
  heading: RefObject<HTMLHeadingElement | null>;
  entry: ModelEntry;
  loading: boolean;
  error: string;
  onRetry: () => void;
  onCancel: () => void;
}) {
  const status = entryStatus(entry);
  const total = modelBytes(entry);
  const progress = entry.download ?? {
    received: status === "installed" ? total : 0,
    total,
    bytesPerSec: 0,
    message: null,
  };
  const value = fraction(progress);
  const percent = Math.floor(value * 100);
  const damaged = status === "damaged";
  const failed = status === "failed" || damaged || (!!error && !loading);
  const title = loading
    ? "Loading the model…"
    : status === "verifying"
      ? "Checking the download…"
      : status === "installed"
        ? "Downloaded"
        : damaged
          ? "This model is damaged"
          : failed
            ? "The download stopped"
            : status === "paused"
              ? "Download paused"
              : `Downloading ${entry.name}`;
  const detail = loading
    ? "Getting it ready to chat. This takes a few seconds."
    : status === "verifying"
      ? "Making sure every byte matches the published model."
      : failed
        ? (entry.damaged?.message ??
          (error || entry.download?.message) ??
          "Something went wrong.")
        : status === "paused"
          ? (entry.download?.message ??
            "Resume whenever you are ready. Nothing is lost.")
          : mobileOS
            ? "Keep Flare open while it downloads. If you switch apps, it pauses and picks up again when you return."
            : "Keep Flare open while it downloads. You can use other apps in the meantime.";
  return (
    <>
      <div className="onboarding-body onboarding-download">
        <ProgressRing value={value} />
        <div
          className="download-percent"
          role="progressbar"
          aria-label={`Downloading ${entry.name}`}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={percent}
          aria-valuetext={`${percent}%, ${formatBytes(progress.received)} of ${formatBytes(total)}`}
        >
          {percent}
          <small>%</small>
        </div>
        <h1 id="onboarding-title" ref={heading} tabIndex={-1}>
          {title}
        </h1>
        <p className="download-figures">
          {formatBytes(progress.received)} of {formatBytes(total)}
          {status === "downloading" && progress.bytesPerSec > 0 && (
            <span>
              {formatEta(total - progress.received, progress.bytesPerSec)}
            </span>
          )}
        </p>
        <p
          className={failed ? "onboarding-error" : "onboarding-intro"}
          role={failed ? "alert" : undefined}
        >
          {detail}
        </p>
      </div>
      <div className="onboarding-actions onboarding-actions-row">
        {status === "downloading" && (
          <>
            <button
              className="onboarding-secondary"
              onClick={() => void modelStore?.pause(entry.id)}
            >
              <Pause size={17} /> Pause
            </button>
            <button className="onboarding-text" onClick={onCancel}>
              Cancel download
            </button>
          </>
        )}
        {(status === "paused" || failed) && !loading && (
          <>
            <button className="onboarding-primary" onClick={onRetry}>
              {failed ? <RotateCw size={17} /> : <Play size={17} />}
              {damaged ? "Download again" : failed ? "Try again" : "Resume"}
            </button>
            <button className="onboarding-text" onClick={onCancel}>
              Cancel download
            </button>
          </>
        )}
      </div>
    </>
  );
}
