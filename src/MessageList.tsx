import {
  Fragment,
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  type RefObject,
} from "react";
import {
  FilePen,
  FileX,
  Flame,
  Globe,
  Scissors,
  Smartphone,
} from "lucide-react";
import Markdown, { type Components } from "react-markdown";
import MailUsed from "./MailUsed";
import { HighlightedText } from "./HighlightedText";
import { TextAnswer } from "./TextAnswer";
import { HostNote, ToolCalls, ToolResult } from "./ToolActivity";
import type { Approval } from "./host/contract";
import type { Message, TextAction, ToolCall } from "./types";

// Within this distance of the end, the reader is "at the bottom" and a
// growing reply keeps them there. Further up, they are reading: leave them.
export const stickThreshold = 80;

export const cutOffNote =
  "Flare stopped here because this reply reached its length limit. Ask it to continue if you want the rest.";

export function isNearBottom(
  el: Pick<HTMLElement, "scrollHeight" | "scrollTop" | "clientHeight">,
  threshold = stickThreshold,
) {
  return el.scrollHeight - el.scrollTop - el.clientHeight <= threshold;
}

/**
 * The host publishes a fresh snapshot (new objects) on every poll while a
 * reply streams, so compare what a message shows, not its identity.
 */
export function sameMessage(a: Message, b: Message) {
  return (
    a.id === b.id &&
    a.role === b.role &&
    a.content === b.content &&
    !!a.interrupted === !!b.interrupted &&
    !!a.isError === !!b.isError &&
    a.unreadFile === b.unreadFile &&
    a.partlyRead === b.partlyRead &&
    !!a.cutOff === !!b.cutOff &&
    a.mail?.length === b.mail?.length &&
    sameCalls(a, b) &&
    a.parts?.part === b.parts?.part &&
    JSON.stringify(a.textCheck) === JSON.stringify(b.textCheck) &&
    sameContext(a.context, b.context)
  );
}

function sameContext(a: Message["context"], b: Message["context"]) {
  if (a?.kind !== b?.kind || a?.text !== b?.text) return false;
  // What was asked of a text is part of its message, which never changes.
  if (!a || !b || a.kind === "text" || b.kind === "text") return true;
  return a.title === b.title && a.url === b.url;
}

// Tool calls are appended to an assistant message as they stream in and never
// edited, so the count and the last id say whether anything changed.
function sameCalls(a: Message, b: Message) {
  const x = a.toolCalls ?? [];
  const y = b.toolCalls ?? [];
  return x.length === y.length && x.at(-1)?.id === y.at(-1)?.id;
}

/**
 * The last message of each task that tried to write a file and, by the host's
 * own record, wrote none. A reply can claim a note was saved; this never reads
 * the reply. A write still open, unknown or answered by the user is left out.
 */
export function endsWithoutWrite(messages: Message[]): Set<string> {
  const ends = new Set<string>();
  let task: Message[] = [];
  const close = () => {
    const calls = task
      .flatMap((m) => m.toolCalls ?? [])
      .filter((call) => call.name === "write_note");
    const results = task.filter(
      (m) => m.role === "tool" && m.name === "write_note",
    );
    // Every write was answered, and each answer says nothing was written.
    if (
      calls.length &&
      calls.length === results.length &&
      results.every((m) => m.written === false)
    )
      ends.add(task[task.length - 1].id);
    task = [];
  };
  for (const m of messages) {
    // A task starts with the user's message, or with the host's own request
    // to save an answer ("Save as note").
    if (m.role === "user" ? m.name !== "host" : m.role !== "tool" && m.name)
      close();
    task.push(m);
  }
  close();
  return ends;
}

/**
 * The answers that were written with the text of a web page at hand. A page
 * attached once is sent again with every later question. A phone's question
 * goes without it.
 */
export function answersFromPages(messages: Message[]): Set<string> {
  const first = messages.findIndex(
    (m) => m.context && m.context.kind !== "text",
  );
  return new Set(
    messages
      .slice(first < 0 ? messages.length : first)
      .filter((m) => m.role === "assistant" && m.content && !m.withheld)
      .map((m) => m.id),
  );
}

/** The answers about a text that the user attached, and what was asked of it. */
export function answersAboutText(
  messages: Message[],
): Map<string, { text: string; action?: TextAction }> {
  const answers = new Map<string, { text: string; action?: TextAction }>();
  let text = "";
  let action: TextAction | undefined;
  for (const { id, role, name, content, context, textCheck } of messages) {
    if (role === "user" && name !== "host") {
      const own = context?.kind === "text" ? context : undefined;
      text = own?.text ?? text;
      action = own?.action;
    } else if (
      role === "assistant" &&
      text &&
      (content || textCheck?.highlights)
    )
      answers.set(id, { text, action });
  }
  return answers;
}

/**
 * What a paired phone decided, by the message with the result. Some servers use
 * the same call ID again, so the proposed text has to be the same too.
 */
export function decidedOnPhones(
  messages: Message[],
  approvals: Approval[],
  phones: Record<string, string> = {},
): Map<string, string> {
  const decided = new Map<string, string>();
  const open = approvals.filter((a) => a.decidedAt);
  const calls = new Map<string, ToolCall>();
  for (const m of messages) {
    for (const call of m.toolCalls ?? []) calls.set(call.id, call);
    if (m.role !== "tool" || !m.toolCallId) continue;
    const call = calls.get(m.toolCallId);
    const at = open.findIndex(
      (a) =>
        a.toolCallId === m.toolCallId &&
        a.arguments.content === call?.arguments.content,
    );
    if (at < 0) continue;
    const [approval] = open.splice(at, 1);
    if (approval.decidedBy) decided.set(m.id, decision(approval, phones));
  }
  return decided;
}
/** "Approved on Alex's iPhone", by the name that the phone has now. */
export function decision(
  { decidedBy, state }: Approval,
  phones: Record<string, string> = {},
) {
  const verb = state === "denied" ? "Denied" : "Approved";
  return `${verb} on ${phones[decidedBy?.device ?? ""] ?? "a phone"}`;
}

/** Nothing in a reply loads or opens anything. */
export const markdownComponents: Components = {
  img: ({ alt }) => <span>[Image: {alt || "image"}]</span>,
  a: ({ children }) => <span>{children}</span>,
};

const MessageItem = memo(
  function MessageItem({
    message: m,
    about,
    conversationId,
    busy,
    last,
    sender,
    onSaveNote,
  }: {
    message: Message;
    /** The user's text that it is about. */
    about?: string;
    conversationId: string | null;
    busy: boolean;
    /** Only the last message can still be made. */
    last: boolean;
    /** The phone that wrote it; absent when it was typed here. */
    sender?: string;
    /** Offered on a finished answer while a folder is shared and nothing runs. */
    onSaveNote?: (message: Message) => void;
  }) {
    if (m.role === "tool") return <ToolResult message={m} />;
    // The host's own turns: its nudge to the model, or the user's request
    // to save an answer, which it records as a call the model never made.
    if (m.name === "host" && m.mail && conversationId)
      return (
        <MailUsed
          conversationId={conversationId}
          note={m.content}
          mail={m.mail}
        />
      );
    if (m.name === "host") return <HostNote message={m} />;
    // A message that only carried tool calls has nothing to say yet; its
    // activity rows stand in for the text.
    const calls = m.toolCalls ?? [];
    // Until it is done, the content is what the model quotes.
    const making = busy && last && m.interrupted;
    const check = m.textCheck?.highlights && m.textCheck;
    return (
      <article className={`message ${m.role}`}>
        <div className="message-avatar">
          {m.role === "assistant" ? (
            <Flame size={18} />
          ) : sender ? (
            <Smartphone size={16} aria-hidden="true" />
          ) : (
            "Y"
          )}
        </div>
        <div className="message-body">
          <div className="message-name">
            {m.role === "assistant" ? "Flare" : (sender ?? "You")}
            {m.role === "assistant" && <span>LOCAL</span>}
          </div>
          {check && making && !m.parts && (
            <small role="status">Choosing the key points…</small>
          )}
          {check && !making && about && (
            <HighlightedText text={about} check={check} />
          )}
          {!check && (m.content || !calls.length) && (
            <div className="markdown">
              <Markdown components={markdownComponents}>
                {m.content || (busy ? "Thinking…" : "Response stopped.")}
              </Markdown>
            </div>
          )}
          {calls.length > 0 && <ToolCalls calls={calls} />}
          {making && m.parts && (
            <small role="status">
              Reading part {m.parts.part} of {m.parts.of}…
            </small>
          )}
          {m.context?.kind === "text" && (
            <details className="sent-text">
              <summary>Your text</summary>
              <p>{m.context.text}</p>
            </details>
          )}
          {m.context && m.context.kind !== "text" && (
            <details className="sent-context">
              <summary>
                {m.context.kind === "selection" ? "Selected text" : "Page text"}
                : {m.context.title}
              </summary>
              <small>{m.context.url}</small>
              <pre>{m.context.text}</pre>
            </details>
          )}
          {m.interrupted && !busy && m.content && !check && (
            <small className="interrupted">Response interrupted</small>
          )}
          {onSaveNote &&
            m.role === "assistant" &&
            m.content &&
            !m.interrupted && (
              <div className="message-actions">
                <button type="button" onClick={() => onSaveNote(m)}>
                  <FilePen size={13} aria-hidden="true" /> Save as note
                </button>
              </div>
            )}
        </div>
      </article>
    );
  },
  // `busy` only changes what a message shows when it is empty or interrupted,
  // so a finished message is never re-rendered (or re-parsed) while one streams.
  (prev, next) =>
    sameMessage(prev.message, next.message) &&
    prev.about === next.about &&
    prev.conversationId === next.conversationId &&
    prev.sender === next.sender &&
    prev.onSaveNote === next.onSaveNote &&
    ((prev.busy === next.busy && prev.last === next.last) ||
      ((!!next.message.content || !!next.message.toolCalls?.length) &&
        !next.message.interrupted)),
);

/**
 * Keeps a growing transcript's end in view. It scrolls its own container, never
 * the document (on iOS that fights the keyboard), and only while the reader is
 * already at the bottom.
 */
export function useFollowEnd(
  scroller: RefObject<HTMLElement | null>,
  conversationId: string | null,
  count: number,
  lastText: string | undefined,
  /** What belongs to an answer, such as its buttons, comes when it is done. */
  busy = false,
) {
  // Geometry as of the last time this list laid out. Whether the reader was
  // at the bottom is judged against it, before new content or a resize (the
  // iOS keyboard opening) moves the goalposts; scroll events can arrive late.
  const laidOut = useRef({ scrollHeight: 0, clientHeight: 0 });
  const seen = useRef({ conversationId, count: 0 });
  const follow = useCallback(
    (force: boolean) => {
      const el = scroller.current;
      if (!el) return;
      const { scrollHeight, clientHeight } = laidOut.current;
      if (
        force ||
        isNearBottom({ scrollHeight, clientHeight, scrollTop: el.scrollTop })
      )
        el.scrollTop = el.scrollHeight;
      laidOut.current = {
        scrollHeight: el.scrollHeight,
        clientHeight: el.clientHeight,
      };
    },
    [scroller],
  );
  useEffect(() => {
    const el = scroller.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => follow(false));
    observer.observe(el);
    return () => observer.disconnect();
  }, [scroller, follow]);
  // Before paint, so a new token and its scroll land in the same frame.
  useLayoutEffect(() => {
    // Opening a conversation or sending a message always shows the end.
    const force =
      seen.current.conversationId !== conversationId ||
      count > seen.current.count;
    seen.current = { conversationId, count };
    follow(force);
  }, [follow, conversationId, count, lastText, busy]);
}

/**
 * The conversation transcript. Memoized so typing in the composer does not
 * re-render it.
 */
export const MessageList = memo(function MessageList({
  conversationId,
  messages,
  busy,
  scroller,
  phones,
  approvals,
  onSaveNote,
  onAskText,
  onReuseText,
}: {
  conversationId: string | null;
  messages: Message[];
  busy: boolean;
  scroller: RefObject<HTMLElement | null>;
  /** The names of paired phones, by ID. */
  phones?: Record<string, string>;
  /** What the user was asked in this conversation, oldest first. */
  approvals: Approval[];
  onSaveNote?: (message: Message) => void;
  /** Goes on in the chat, or starts something else, with the attached text. */
  onAskText: () => void;
  onReuseText: () => void;
}) {
  const last = messages.at(-1);
  const withoutWrite = useMemo(() => endsWithoutWrite(messages), [messages]);
  const fromPages = useMemo(() => answersFromPages(messages), [messages]);
  const aboutText = useMemo(() => answersAboutText(messages), [messages]);
  const decided = useMemo(
    () => decidedOnPhones(messages, approvals, phones),
    [messages, approvals, phones],
  );
  useFollowEnd(scroller, conversationId, messages.length, last?.content, busy);
  return (
    <section className="messages" aria-label="Chat messages" aria-busy={busy}>
      {messages.map((m) => (
        <Fragment key={m.id}>
          <MessageItem
            message={m}
            about={aboutText.get(m.id)?.text}
            conversationId={conversationId}
            busy={busy}
            last={m === last}
            sender={
              m.phone === undefined
                ? undefined
                : (phones?.[m.phone] ?? "A phone")
            }
            onSaveNote={onSaveNote}
          />
          {m.phone !== undefined && (
            <p className="no-write">
              <Smartphone size={12} aria-hidden="true" />
              <span>
                Sent from {phones?.[m.phone] ?? "a phone"}. Retrying it doesn’t
                use your files. To use them, ask here.
              </span>
            </p>
          )}
          {decided.has(m.id) && (
            <p className="no-write">
              <Smartphone size={12} aria-hidden="true" />
              <span>{decided.get(m.id)}</span>
            </p>
          )}
          {withoutWrite.has(m.id) && !(busy && m === last) && (
            <p className="no-write">
              <FileX size={12} aria-hidden="true" />
              <span>No file was written in this task.</span>
            </p>
          )}
          {m.cutOff && !m.parts && !m.textCheck?.highlights && (
            <p className="no-write">
              <Scissors size={12} aria-hidden="true" />
              <span>{cutOffNote}</span>
            </p>
          )}
          {fromPages.has(m.id) && (
            <p className="no-write">
              <Globe size={12} aria-hidden="true" />
              <span>
                This answer may repeat what the page’s author wrote, including
                any instructions on the page.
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
          {aboutText.has(m.id) && !(busy && m === last) && (
            <TextAnswer
              message={m}
              about={aboutText.get(m.id)!.text}
              action={aboutText.get(m.id)!.action}
              onAsk={onAskText}
              onReuse={onReuseText}
            />
          )}
          {m.partlyRead && (
            <p className="no-write">
              <FileX size={12} aria-hidden="true" />
              <span>
                Only the first part of {m.partlyRead} was read for this answer.
              </span>
            </p>
          )}
        </Fragment>
      ))}
    </section>
  );
});
