import { useEffect, useRef, useState } from "react";
import {
  describeNode,
  phoneControl,
  type PhoneStatus,
  type PhoneTree,
  type Screenshot,
} from "./phone-control";

const TAP_TARGET = "Tap target";

/**
 * Hidden developer screen for the phone actuator, Android only. It proves the
 * pipeline end to end: ask for the accessibility permission, read the node
 * tree of the window in front (this app), and tap one of its buttons through
 * the service. Nothing here is reachable by the model.
 */
export default function PhoneDev() {
  const phone = phoneControl;
  const [status, setStatus] = useState<PhoneStatus | null>(null);
  const [tree, setTree] = useState<PhoneTree | null>(null);
  const [shot, setShot] = useState<Screenshot | null>(null);
  const [taps, setTaps] = useState(0);
  const [pkg, setPkg] = useState("com.android.settings");
  const [typed, setTyped] = useState("");
  const [log, setLog] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const typeTarget = useRef<HTMLInputElement>(null);

  const note = (line: string) =>
    setLog((prev) =>
      [`${new Date().toLocaleTimeString()} ${line}`, ...prev].slice(0, 30),
    );

  async function run(label: string, work: () => Promise<string>) {
    if (!phone) return;
    setBusy(true);
    try {
      note(`${label}: ${await work()}`);
    } catch (error) {
      note(`${label} failed: ${String(error)}`);
    } finally {
      setBusy(false);
    }
  }

  async function refreshStatus() {
    if (!phone) return null;
    const next = await phone.status();
    setStatus(next);
    return next;
  }
  useEffect(() => {
    void refreshStatus().catch((error) =>
      note(`status failed: ${String(error)}`),
    );
    // Settings may have been changed while the app was in the background.
    const onVisible = () => {
      if (document.visibilityState === "visible")
        void refreshStatus().catch(() => undefined);
    };
    document.addEventListener("visibilitychange", onVisible);
    return () => document.removeEventListener("visibilitychange", onVisible);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  if (!phone) return null;

  const readTree = async () => {
    const next = await phone.tree({ maxNodes: 300 });
    setTree(next);
    return next;
  };

  return (
    <div className="phone-dev">
      <p className="phone-dev-status" role="status">
        {status
          ? `Service ${status.serviceEnabled ? "on" : "off"} · Android API ${status.apiLevel} · screenshots ${status.canScreenshot ? "yes" : "no"}${
              status.foregroundPackage
                ? ` · front: ${status.foregroundPackage}`
                : ""
            }`
          : "Checking the service…"}
      </p>
      <div className="phone-dev-row">
        <button
          type="button"
          disabled={busy}
          onClick={() =>
            run("permission", async () => {
              await phone.requestPermission();
              return "opened Settings > Accessibility; turn on Flare Desk, then come back.";
            })
          }
        >
          Open accessibility settings
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() =>
            run("status", async () => {
              const next = await refreshStatus();
              return next?.serviceEnabled ? "service is on" : "service is off";
            })
          }
        >
          Refresh status
        </button>
      </div>

      <div className="phone-dev-row">
        <button
          type="button"
          disabled={busy}
          onClick={() =>
            run("read screen", async () => {
              const next = await readTree();
              return `${next.package ?? "?"} · ${next.nodes.length} nodes${next.truncated ? " (truncated)" : ""} · generation ${next.generation}`;
            })
          }
        >
          Read this screen
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() =>
            run("screenshot", async () => {
              const next = await phone.screenshot({ maxDimension: 480 });
              setShot(next);
              return `${next.width}×${next.height} ${next.mime}, ${Math.round((next.base64.length * 3) / 4 / 1024)} KB`;
            })
          }
        >
          Screenshot
        </button>
      </div>

      <div className="phone-dev-row">
        <button
          type="button"
          className="phone-dev-target"
          onClick={() => setTaps((n) => n + 1)}
        >
          {TAP_TARGET} ({taps} {taps === 1 ? "tap" : "taps"})
        </button>
        <button
          type="button"
          className="primary"
          disabled={busy}
          onClick={() =>
            run("tap demo", async () => {
              const next = await readTree();
              const target = next.nodes.find((n) =>
                (n.text ?? n.description ?? "").startsWith(TAP_TARGET),
              );
              if (!target)
                return `no node starting with “${TAP_TARGET}” among ${next.nodes.length} nodes`;
              const result = await phone.tap({
                target: { kind: "node", id: target.id },
                generation: next.generation,
              });
              return `tapped #${target.id} ${target.class} via ${result.detail ?? "?"}; the counter should now read one more.`;
            })
          }
        >
          Run tap demo
        </button>
      </div>

      <div className="phone-dev-row">
        <input
          ref={typeTarget}
          aria-label="Type target"
          placeholder="Type target"
          value={typed}
          onChange={(e) => setTyped(e.target.value)}
        />
        <button
          type="button"
          disabled={busy}
          onClick={() =>
            run("type demo", async () => {
              // Find this page's field in the service's view of the screen:
              // the editable node whose bounds contain the field's center.
              const rect = typeTarget.current?.getBoundingClientRect();
              if (!rect) return "no field";
              const scale = window.devicePixelRatio;
              const cx = (rect.left + rect.width / 2) * scale;
              const cy = (rect.top + rect.height / 2) * scale;
              const next = await readTree();
              const field = next.nodes.find(
                (n) =>
                  n.editable &&
                  n.bounds.left <= cx &&
                  cx <= n.bounds.right &&
                  n.bounds.top <= cy &&
                  cy <= n.bounds.bottom,
              );
              if (!field)
                return `no editable node at ${Math.round(cx)},${Math.round(cy)} among ${next.nodes.length} nodes`;
              const result = await phone.typeText({
                text: "hello from the service",
                node: field.id,
                generation: next.generation,
              });
              return `${result.detail ?? "done"} into #${field.id} ${field.class}; the field should now show the text.`;
            })
          }
        >
          Run type demo
        </button>
      </div>

      <div className="phone-dev-row">
        <input
          aria-label="Package to open"
          value={pkg}
          onChange={(e) => setPkg(e.target.value)}
          spellCheck={false}
        />
        <button
          type="button"
          disabled={busy || !pkg.trim()}
          onClick={() =>
            run("launch", async () => {
              await phone.launch(pkg.trim());
              return `opened ${pkg.trim()}; switch back to Flare Desk to continue.`;
            })
          }
        >
          Open app
        </button>
      </div>

      <div className="phone-dev-row">
        <button
          type="button"
          disabled={busy}
          onClick={() =>
            run("swipe", async () => {
              // The service refuses if the start point changes after the read:
              // let the disabled buttons reach it first, and draw no tree.
              await new Promise((done) => setTimeout(done, 700));
              const { screen, generation } = await phone.tree();
              const x = Math.round(screen.width / 2);
              await phone.swipe({
                from: { x, y: Math.round(screen.height * 0.7) },
                to: { x, y: Math.round(screen.height * 0.3) },
                generation,
              });
              return "swiped up";
            })
          }
        >
          Swipe up
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() =>
            run("back", async () => {
              const { generation } = await phone.tree();
              await phone.press({ key: "back", generation });
              return "pressed";
            })
          }
        >
          Back
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() =>
            run("home", async () => {
              await phone.press({ key: "home" });
              return "pressed";
            })
          }
        >
          Home
        </button>
      </div>

      {shot && (
        <img
          className="phone-dev-shot"
          alt="Screenshot taken through the accessibility service"
          src={`data:${shot.mime};base64,${shot.base64}`}
          width={shot.width}
          height={shot.height}
        />
      )}
      {tree && (
        <pre className="phone-dev-tree">
          {tree.nodes.map(describeNode).join("\n")}
        </pre>
      )}
      {log.length > 0 && <pre className="phone-dev-log">{log.join("\n")}</pre>}
    </div>
  );
}
