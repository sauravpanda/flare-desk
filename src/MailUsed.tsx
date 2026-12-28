import { useState } from "react";
import { ExternalLink, Mail } from "lucide-react";
import { gmail } from "./host/gmail";
import type { MailSource } from "./types";

const day = new Intl.DateTimeFormat(undefined, { dateStyle: "medium" });

/**
 * What the app looked up in the user's mail for the answer below it. All of it
 * is the host's own record. Nothing here comes from the model.
 */
export default function MailUsed({
  conversationId,
  note,
  mail,
}: {
  conversationId: string;
  note: string;
  mail: MailSource[];
}) {
  const [error, setError] = useState("");
  return (
    <section className="mail-used" aria-label="Emails used for this answer">
      <p>
        <Mail size={12} aria-hidden="true" />
        <span>{note}</span>
      </p>
      {mail.length > 0 && (
        <ul>
          {mail.map((m) => (
            <li key={m.id}>
              <div>
                <strong>{m.subject || "(no subject)"}</strong>
                <span>
                  {m.name ? `${m.name} <${m.address}>` : m.address} ·{" "}
                  {m.date ? day.format(m.date) : "no date"}
                </span>
                {m.suspicious && (
                  <small>
                    Check this sender. The name and the address may not belong
                    together.
                  </small>
                )}
                {m.cut && <small>Only a part of it was read.</small>}
                {m.quoted && <small>Quoted text was left out.</small>}
              </div>
              {gmail && (
                <button
                  type="button"
                  aria-label={`Open “${m.subject || "(no subject)"}” in Gmail`}
                  onClick={() => {
                    setError("");
                    gmail!
                      .open(conversationId, m.id)
                      .catch((e) => setError(String(e)));
                  }}
                >
                  <ExternalLink size={12} aria-hidden="true" /> Open in Gmail
                </button>
              )}
            </li>
          ))}
        </ul>
      )}
      {mail.length > 0 && (
        <p>
          Other people wrote these emails, and what a stranger writes can
          mislead the model. Check the answer before you act on it.
        </p>
      )}
      {error && (
        <p className="error-text" role="alert">
          {error}
        </p>
      )}
    </section>
  );
}
