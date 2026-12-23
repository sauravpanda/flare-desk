import { useState, useSyncExternalStore } from "react";
import { FolderOpen } from "lucide-react";
import { desk } from "./host/client";

/**
 * Every folder still shared with the file tools, each with a way to stop. The
 * composer only shows the current conversation's folder, so without this list
 * a grant could stay live out of sight.
 */
export default function SharedFolders() {
  const { snapshot } = useSyncExternalStore(desk.subscribe, desk.getState);
  const grants = (snapshot?.grants ?? []).filter((g) => !g.revokedAt);
  const [stopping, setStopping] = useState<string | null>(null);
  const [failure, setFailure] = useState<{ id: string; text: string } | null>(
    null,
  );
  // An entry goes away only when the host reports its grant as revoked.
  async function stop(id: string) {
    setFailure(null);
    setStopping(id);
    try {
      await desk.revokeGrant(id);
    } catch (e) {
      setFailure({ id, text: String(e) });
    } finally {
      setStopping(null);
    }
  }
  return (
    <section className="shared-folders" aria-labelledby="shared-folders-title">
      <h3 id="shared-folders-title">Shared folders</h3>
      {grants.length ? (
        <ul>
          {grants.map((g) => (
            <li key={g.id}>
              <FolderOpen size={14} aria-hidden="true" />
              <div>
                <strong>{g.label}</strong>
                <small>{g.root}</small>
              </div>
              <button
                type="button"
                aria-label={`Stop sharing ${g.label}`}
                disabled={stopping !== null}
                onClick={() => void stop(g.id)}
              >
                {stopping === g.id ? "Stopping…" : "Stop sharing"}
              </button>
              {failure?.id === g.id && (
                <p className="error-text" role="alert">
                  {failure.text}
                </p>
              )}
            </li>
          ))}
        </ul>
      ) : (
        <p>No folders are shared.</p>
      )}
    </section>
  );
}
