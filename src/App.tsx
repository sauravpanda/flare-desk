import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import {
  AlertTriangle,
  ArrowUp,
  ArrowUpRight,
  Check,
  ChevronDown,
  Code2,
  Flame,
  FolderOpen,
  Mail,
  Leaf,
  MessageSquare,
  Monitor,
  Moon,
  Plus,
  Search,
  Server,
  Settings2,
  ShieldCheck,
  Sparkles,
  Square,
  Sun,
  Trash2,
  X,
  Zap,
} from "lucide-react";
import { checkServer, NoModelError, normalizeEndpoint } from "./api";
import { desk, desktopTools, historyFiles, nativeModels } from "./host/client";
import { closedTwice } from "./host/closed";
import { gmail, LEFT_IN_STORAGE } from "./host/gmail";
import NativeModelFields, { fileName, type ModelState } from "./NativeModel";
import {
  isActive,
  isWaiting,
  type Capabilities,
  type NoteDraft,
  type ReviewOutcome,
  type Submit,
} from "./host/contract";
import { ApprovalCard } from "./ToolActivity";
import { ReviewCard } from "./ReviewCard";
import { SaveNoteDialog } from "./SaveNote";
import { defaults } from "./types";
import type { Conversation, Message, Settings, PageContext } from "./types";
import { isExtension } from "./browser-context";
import Companion, { PlaceSwitch, type Place } from "./Companion";
import { chatTitle } from "./chat-title";
import ContextAttachment from "./ContextAttachment";
import GmailAccount from "./GmailAccount";
import Onboarding from "./Onboarding";
import ModelManager from "./ModelManager";
import PairedPhones from "./PairedPhones";
import PhoneDev from "./PhoneDev";
import { pairedLaptop, pairedPhones } from "./host/companion";
import { phoneControl } from "./phone-control";
import SharedFolders from "./SharedFolders";
import { TextActionsDialog, TextStart } from "./TextActions";
import { useTextCapture } from "./text-capture";
import {
  attachedText,
  emptyDraft,
  textMessage,
  type TextDraft,
} from "./text-actions";
import YourData from "./YourData";
import { MessageList } from "./MessageList";
import { catalogName, modelStore } from "./models";
import { phoneQuery, useKeyboardInset, useMediaQuery } from "./phone";
import { parseAppearance, useTheme, type Appearance } from "./theme";

const suggestions = [
  {
    icon: Sparkles,
    label: "Make room for an idea",
    detail: "Find a fresh angle on something",
    prompt:
      "Help me brainstorm a creative project. Start by asking me about my interests.",
  },
  {
    icon: Code2,
    label: "Work through the tricky part",
    detail: "A little help with your code",
    prompt:
      "Help me work through a coding problem. Ask me what I am building and where I am stuck.",
  },
  {
    icon: Leaf,
    label: "Bring a little clarity",
    detail: "Turn a busy mind into a plan",
    prompt:
      "Help me organize my day. Ask me what I need to get done, then help me prioritize.",
  },
];
export default function App() {
  const host = useSyncExternalStore(desk.subscribe, desk.getState);
  const conversations = host.snapshot?.conversations ?? [];
  const settings = host.snapshot?.settings ?? defaults;
  const onDevice = settings.runtime === "native";
  const runningTask = host.snapshot?.tasks.find(isActive);
  const busy = !!runningTask || !host.snapshot || !!host.error;
  const [activeId, setActiveId] = useState<string | null>(null);
  // Whose work the main area shows. A laptop's never mixes with this phone's.
  const [place, setPlace] = useState<Place>("phone");
  const [draft, setDraft] = useState("");
  const [query, setQuery] = useState("");
  // `unsent` is set only when a message could not be sent, so that no other
  // failure offers to send one again.
  const [problem, setProblem] = useState<{
    text: string;
    unsent?: { retry: boolean; text: string };
  }>({ text: "" });
  const error = problem.text;
  const setError = (text: string) => setProblem({ text });
  const storageError = host.error;
  const [status, setStatus] = useState<ServerStatus>("checking");
  const [offlineEndpoint, setOfflineEndpoint] = useState<string | null>(null);
  /** Takes what Test connection found, so the status line says the same. */
  const showTested = useRef<(endpoint: string, status: ServerStatus) => void>(
    () => {},
  );
  /** Asks the server again, whatever the status line says. */
  const recheckServer = useRef(() => {});
  const [showSettings, setShowSettings] = useState(false);
  // "Save as note": the answer being saved and the host's draft for it.
  const [noteDraft, setNoteDraft] = useState<{
    message: Message;
    draft: NoteDraft;
  } | null>(null);
  const [noteError, setNoteError] = useState("");
  // Settings previews an appearance live; closing without saving reverts it.
  const [previewAppearance, setPreviewAppearance] = useState<Appearance | null>(
    null,
  );
  useTheme(previewAppearance ?? parseAppearance(settings.appearance));
  const [context, setContext] = useState<PageContext | null>(null);
  // A text to do something with. It outlives its dialog until it is sent.
  const [textDraft, setTextDraft] = useState<TextDraft>(emptyDraft);
  const [textOpen, setTextOpen] = useState(false);
  const [textError, setTextError] = useState("");
  // Whether the selected model's context has room for the folder tools; the
  // host decides and explains, the composer shows it.
  const [capabilities, setCapabilities] = useState<Capabilities | null>(null);
  useEffect(() => {
    if (!desktopTools) return;
    let live = true;
    desk
      .capabilities()
      .then((c) => live && setCapabilities(c))
      .catch(() => live && setCapabilities(null));
    return () => {
      live = false;
    };
  }, [
    settings.runtime,
    settings.modelPath,
    settings.tokenizerPath,
    settings.endpoint,
    settings.systemPrompt,
  ]);
  const toolsNote =
    capabilities && !capabilities.tools ? capabilities.toolsNote : null;
  const [historyOpen, setHistoryOpen] = useState(false);
  const isPhone = useMediaQuery(phoneQuery) && !isExtension;
  // The side panel and phones share the header nav; only phones get a modal drawer.
  const compact = isExtension || isPhone;
  const drawerOpen = isPhone && historyOpen;
  useKeyboardInset(isPhone);
  // First run on-device without a model: guided setup instead of an empty
  // chat. Once finished or skipped it stays out of the way (Settings has the
  // same model list and can reopen it). The extension never shows it.
  const needsModel =
    !!modelStore && !!host.snapshot && onDevice && !settings.modelPath;
  const [onboarding, setOnboarding] = useState(false);
  useEffect(() => {
    if (needsModel && localStorage.getItem(onboardingKey) !== "done")
      setOnboarding(true);
  }, [needsModel]);
  const [setupDone, setSetupDone] = useState(
    () => localStorage.getItem(onboardingKey) === "done",
  );
  // The desktop default is a Flare server, which a new user may not have.
  // Offer both ways to start; nothing changes until one is chosen.
  const offerSetup =
    desktopTools &&
    !!modelStore &&
    !!host.snapshot &&
    !onDevice &&
    offlineEndpoint === settings.endpoint &&
    !settings.modelPath &&
    !conversations.length &&
    !setupDone;
  function closeOnboarding() {
    localStorage.setItem(onboardingKey, "done");
    setSetupDone(true);
    setOnboarding(false);
  }
  const historyToggle = useRef<HTMLButtonElement>(null);
  const drawer = useRef<HTMLElement>(null);
  const textarea = useRef<HTMLTextAreaElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const active = conversations.find((c) => c.id === activeId);
  const messages = active?.messages ?? noMessages;

  // Needs the app's host, which works through long texts.
  const textOnPhone = isPhone && !!nativeModels;
  const changeText = useCallback(
    (change: Partial<TextDraft>) =>
      setTextDraft((before) => ({ ...before, ...change })),
    [],
  );
  const showShared = useCallback(() => {
    setTextError("");
    setTextOpen(true);
  }, []);
  const textCapture = useTextCapture(
    textDraft,
    changeText,
    // Not over the setup or another dialog.
    !!host.snapshot &&
      !onboarding &&
      !(needsModel && !setupDone) &&
      !showSettings &&
      !noteDraft,
    showShared,
  );
  const ownText = useMemo(() => attachedText(messages), [messages]);
  const askText = useCallback(() => textarea.current?.focus(), []);
  const reuseText = useCallback(() => {
    if (!ownText) return;
    const { text, source, action = "summary", say = "" } = ownText;
    setTextDraft({ text, source, action, say, missing: "", shared: null });
    setTextError("");
    setTextOpen(true);
  }, [ownText]);

  const activeTask = host.snapshot?.tasks
    .filter((t) => t.conversationId === activeId)
    .at(-1);
  // An approved write whose result was never recorded. The review card explains
  // it, so the task's own error line would only repeat it.
  const reviewTask = activeTask?.needsReview ? activeTask : undefined;
  const taskError = reviewTask ? "" : (activeTask?.error ?? "");
  // The review the user put off ("Decide later"), until the app reloads.
  const [reviewLater, setReviewLater] = useState<string | null>(null);
  // Folder tools: a live grant picked here, or the one this conversation's
  // last task from this device used. A phone's message never gets a folder, nor
  // does retrying one, and that says nothing about the next question here.
  // Revoked grants drop out of both.
  const ownTask = host.snapshot?.tasks
    .filter((t) => t.conversationId === activeId && !t.limited && !t.remote)
    .at(-1);
  // Questions about mail: turned on here, or on for this conversation's last
  // task. One that has used mail never gets a folder again, and neither does one
  // about a text that somebody else may have written.
  const [mailAccount, setMailAccount] = useState<string | null>(null);
  useEffect(() => {
    // It may have changed in Settings. A build without Gmail has no command.
    if (!showSettings)
      gmail
        ?.status()
        .then((status) =>
          setMailAccount(status.leftover ? null : status.account),
        )
        .catch(() => setMailAccount(null));
  }, [showSettings]);
  const [pickedMail, setPickedMail] = useState<boolean | null>(null);
  useEffect(() => setPickedMail(null), [activeId]);
  const usedMail = !!host.snapshot?.tasks.some(
    (t) => t.conversationId === activeId && t.mail,
  );
  const askMail = !!mailAccount && (pickedMail ?? !!ownTask?.mail);
  const grants = (host.snapshot?.grants ?? []).filter((g) => !g.revokedAt);
  const [pickedGrant, setPickedGrant] = useState<string | null>(null);
  const [choosingFolder, setChoosingFolder] = useState(false);
  const grant =
    askMail || usedMail || ownText
      ? null
      : (grants.find((g) => g.id === pickedGrant) ??
        grants.find((g) => g.id === ownTask?.grantId) ??
        null);
  const needsReview = new Set(
    host.snapshot?.tasks
      .filter((t) => t.needsReview)
      .map((t) => t.conversationId),
  );
  const waiting = !!activeTask && isWaiting(activeTask);
  const pendingApproval = waiting
    ? (host.snapshot?.approvals ?? []).find(
        (a) => a.taskId === activeTask.id && a.state === "pending",
      )
    : undefined;
  const allTasks = host.snapshot?.tasks;
  const allApprovals = host.snapshot?.approvals;
  const approvals = useMemo(() => {
    const own = new Set(
      allTasks?.filter((t) => t.conversationId === activeId).map((t) => t.id),
    );
    return (allApprovals ?? []).filter((a) => own.has(a.taskId));
  }, [allTasks, allApprovals, activeId]);
  const grantId = grant?.id ?? null;
  const openSaveNote = useCallback(
    async (message: Message) => {
      if (!activeId || !grantId) return;
      setError("");
      try {
        const draft = await desk.noteDraft(activeId, message.id, grantId);
        setNoteError("");
        setNoteDraft({ message, draft });
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
      }
    },
    [activeId, grantId],
  );
  async function saveNote(path: string, content: string) {
    if (!noteDraft || !activeId) return;
    setNoteError("");
    try {
      await desk.saveNote({
        idempotencyKey: crypto.randomUUID(),
        conversationId: activeId,
        messageId: noteDraft.message.id,
        grantId: noteDraft.draft.grantId,
        path,
        content,
      });
      setNoteDraft(null);
    } catch (e) {
      // Shown inside the dialog: it is modal, so the page's own error line
      // would sit behind it, and the user's edits must stay.
      setNoteError(e instanceof Error ? e.message : String(e));
    }
  }
  async function shareFolder() {
    setError("");
    setChoosingFolder(true);
    try {
      const shared = await desk.shareFolder();
      if (shared) setPickedGrant(shared.id);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setChoosingFolder(false);
    }
  }
  async function decide(action: "approve" | "deny") {
    if (!pendingApproval) return;
    setError("");
    try {
      await desk[action](pendingApproval.id);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }
  async function settle(outcome: ReviewOutcome) {
    if (!reviewTask) return;
    setError("");
    try {
      await desk.settleAction(reviewTask.id, outcome);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }
  useEffect(() => {
    if (!activeId && runningTask) setActiveId(runningTask.conversationId);
  }, [activeId, runningTask?.conversationId]);
  useEffect(() => {
    if (onDevice) {
      // No server to probe; the engine validates the model when it loads.
      setStatus(
        settings.modelPath && settings.tokenizerPath ? "online" : "offline",
      );
      return;
    }
    const { endpoint } = settings;
    let abort: AbortController | undefined;
    let state: ServerStatus = "checking";
    // A replaced check is aborted, which says nothing about the server.
    let current = true;
    const show = (next: ServerStatus) => {
      state = next;
      setStatus(next);
      setOfflineEndpoint(next === "offline" ? endpoint : null);
    };
    async function check() {
      if (abort) return;
      const running = (abort = new AbortController());
      const timer = setTimeout(() => running.abort(), 5000);
      const found = await serverStatus(checkServer(endpoint, running.signal));
      clearTimeout(timer);
      // Test connection may have answered meanwhile, and aborted this one.
      if (abort !== running) return;
      abort = undefined;
      if (current) show(found);
    }
    showTested.current = (tested, result) => {
      if (tested !== endpoint) return;
      abort?.abort();
      abort = undefined;
      show(result);
    };
    recheckServer.current = () => void check();
    // The server may be started after the app. Rechecks are quiet: the status
    // stays as it is until one succeeds.
    const recheck = () => {
      if (
        (state === "offline" || state === "no-model") &&
        document.visibilityState === "visible"
      )
        void check();
    };
    setStatus("checking");
    setOfflineEndpoint(null);
    void check();
    const retry = setInterval(recheck, 15_000);
    window.addEventListener("focus", recheck);
    document.addEventListener("visibilitychange", recheck);
    return () => {
      current = false;
      showTested.current = () => {};
      recheckServer.current = () => {};
      abort?.abort();
      clearInterval(retry);
      window.removeEventListener("focus", recheck);
      document.removeEventListener("visibilitychange", recheck);
    };
  }, [onDevice, settings.endpoint, settings.modelPath, settings.tokenizerPath]);
  // A server that went away is noticed by the message that failed. Without this
  // the status line would still say that it is connected.
  const failedTask = activeTask?.state === "failed" ? activeTask.id : null;
  useEffect(() => {
    if (failedTask) recheckServer.current();
  }, [failedTask]);
  useEffect(() => {
    const handler = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "n") {
        event.preventDefault();
        if (!busy) {
          setPlace("phone");
          setActiveId(null);
          setPickedGrant(null);
          setContext(null);
          setDraft("");
          setError("");
          textarea.current?.focus();
        }
      }
    };
    window.addEventListener("keydown", handler);
    return () => window.removeEventListener("keydown", handler);
  }, [busy]);
  useEffect(() => {
    if (!isPhone) {
      setHistoryOpen(false);
      return;
    }
    if (!drawerOpen) return;
    // Modal drawer: move focus in, close on Escape, and return focus on close.
    const toggle = historyToggle.current;
    drawer.current?.focus();
    const handler = (event: KeyboardEvent) => {
      if (event.key === "Escape") setHistoryOpen(false);
    };
    window.addEventListener("keydown", handler);
    return () => {
      window.removeEventListener("keydown", handler);
      // focusVisible (where supported) avoids a focus ring after a tap.
      if (toggle?.isConnected)
        toggle.focus({
          preventScroll: true,
          focusVisible: false,
        } as FocusOptions);
    };
  }, [isPhone, drawerOpen]);
  function openSettings() {
    setHistoryOpen(false);
    setShowSettings(true);
  }

  function newChat() {
    if (busy) return;
    setPlace("phone");
    setActiveId(null);
    setPickedGrant(null);
    setContext(null);
    setHistoryOpen(false);
    setDraft("");
    setError("");
    // The phone's keyboard would cover what can be done with a text.
    if (!textOnPhone) textarea.current?.focus();
  }
  /** Opens the screen for a text, with what is already known about it. */
  function openText(known: Partial<TextDraft>) {
    setTextDraft((before) => ({ ...before, ...known }));
    setTextError("");
    textCapture.check();
    setTextOpen(true);
  }
  /** Always a new conversation: the model then sees only this text. */
  async function startText() {
    if (busy) return;
    const { title, message } = textMessage(textDraft);
    const id = crypto.randomUUID();
    setTextError("");
    try {
      await desk.submit({
        idempotencyKey: crypto.randomUUID(),
        conversation: { id, title, updatedAt: Date.now(), messages: [message] },
        settings,
        retryOf: null,
        grantId: null,
      });
      textCapture.sent(textDraft.shared);
      setError("");
      setActiveId(id);
      setTextOpen(false);
      setTextDraft(emptyDraft);
    } catch (e) {
      setTextError(e instanceof Error ? e.message : String(e));
    }
  }
  async function send(retry = false, text = draft) {
    if (busy || (!retry && !text.trim())) return;
    const user: Message = {
      id: crypto.randomUUID(),
      role: "user",
      content: text.trim(),
      ...(context ? { context } : {}),
    };
    // The user's latest message, not a note the host wrote to the model (a
    // user turn with name "host"): a retry restarts from the real question.
    let lastUserIndex = messages.length - 1;
    while (
      lastUserIndex >= 0 &&
      (messages[lastUserIndex].role !== "user" ||
        messages[lastUserIndex].name === "host")
    )
      lastUserIndex -= 1;
    if (retry && lastUserIndex < 0) return;
    const history = retry
      ? messages.slice(0, lastUserIndex + 1)
      : [...messages, user];
    const id = activeId ?? crypto.randomUUID();
    const next: Conversation = {
      id,
      title: active?.title ?? chatTitle(user.content),
      updatedAt: Date.now(),
      messages: history,
    };
    setError("");
    try {
      const submit = askMail
        ? gmail!.ask
        : (input: Submit) => desk.submit(input);
      await submit({
        idempotencyKey: crypto.randomUUID(),
        conversation: next,
        settings,
        retryOf: retry ? (activeTask?.id ?? null) : null,
        // A shared folder stays shared, but the tools are only offered to a
        // model whose context has room for them.
        grantId: toolsNote ? null : (grant?.id ?? null),
      });
      setActiveId(id);
      setContext(null);
      setHistoryOpen(false);
      setDraft("");
    } catch (e) {
      setProblem({
        text: e instanceof Error ? e.message : String(e),
        unsent: { retry, text },
      });
    }
  }

  return (
    <div
      className={`app-shell ${isExtension ? "extension-shell" : ""} ${isPhone ? "phone-shell" : ""} ${historyOpen ? "history-open" : ""}`}
    >
      {drawerOpen && (
        <div
          className="drawer-scrim"
          aria-hidden="true"
          onClick={() => setHistoryOpen(false)}
        />
      )}
      <aside
        id="conversation-drawer"
        ref={drawer}
        className="sidebar"
        inert={(isPhone && !historyOpen) || onboarding}
        {...(isPhone && {
          role: "dialog",
          "aria-modal": drawerOpen,
          "aria-label": "Conversations",
          tabIndex: -1,
        })}
      >
        {isPhone && (
          <button
            className="drawer-close"
            aria-label="Close conversations"
            onClick={() => setHistoryOpen(false)}
          >
            <X size={20} />
          </button>
        )}
        <a
          className="brand"
          href="#"
          onClick={(e) => {
            e.preventDefault();
            newChat();
          }}
        >
          <span className="brand-icon">
            <Flame size={21} fill="currentColor" />
          </span>
          flare<span className="brand-desk">desk</span>
          <span className="alpha">ALPHA</span>
        </a>
        <button className="new-chat" onClick={newChat} disabled={busy}>
          <Plus size={17} /> New conversation <kbd>⌘ N</kbd>
        </button>
        <label className="search">
          <Search size={15} />
          <input
            aria-label="Search conversations"
            placeholder="Find a conversation"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
        </label>
        <div className="section-label">
          YOUR SPACE{" "}
          <span>{conversations.length.toString().padStart(2, "0")}</span>
        </div>
        <nav aria-label="Conversations" className="conversations">
          {conversations
            .filter((c) => c.title.toLowerCase().includes(query.toLowerCase()))
            .map((c) => (
              <div
                key={c.id}
                className={`conversation ${activeId === c.id ? "selected" : ""}`}
              >
                <button
                  disabled={busy}
                  onClick={() => {
                    setPlace("phone");
                    setActiveId(c.id);
                    setPickedGrant(null);
                    setContext(null);
                    setHistoryOpen(false);
                    setDraft("");
                    setError("");
                  }}
                >
                  {needsReview.has(c.id) ? (
                    <AlertTriangle size={15} aria-label="Needs your review:" />
                  ) : (
                    <MessageSquare size={15} />
                  )}
                  <span>{c.title}</span>
                </button>
                <button
                  className="delete-chat"
                  aria-label={`Delete ${c.title}`}
                  disabled={busy}
                  onClick={() => {
                    void desk
                      .deleteConversation(c.id)
                      .then((gone) => {
                        if (gone === false)
                          setError(
                            `The conversation is deleted. ${LEFT_IN_STORAGE}`,
                          );
                      })
                      .catch((e) => setError(String(e)));
                    if (activeId === c.id) {
                      setActiveId(null);
                      setError("");
                    }
                  }}
                >
                  <Trash2 size={13} />
                </button>
              </div>
            ))}
          {!conversations.length && (
            <div className="empty-history">
              <MessageSquare size={22} />
              <p>
                A little space for
                <br />
                your next big thought.
              </p>
              <span>Your conversations will live here.</span>
            </div>
          )}
          {!!conversations.length &&
            !conversations.some((c) =>
              c.title.toLowerCase().includes(query.toLowerCase()),
            ) && <p className="no-results">No conversations found.</p>}
        </nav>
        <div className="sidebar-bottom">
          <div className="local-note">
            <ShieldCheck size={17} />
            <div>
              At home on your device
              <small>Local inference. Your own space.</small>
            </div>
          </div>
          <button
            className="settings-button"
            onClick={openSettings}
            disabled={busy}
          >
            <Settings2 size={17} /> Settings <span>v0.1</span>
          </button>
        </div>
      </aside>
      <main inert={drawerOpen || onboarding}>
        <header>
          {compact && (
            <div className="extension-nav">
              <button
                ref={historyToggle}
                aria-label="Toggle conversation history"
                aria-expanded={historyOpen}
                aria-controls="conversation-drawer"
                onClick={() => setHistoryOpen(!historyOpen)}
              >
                <MessageSquare size={16} />
              </button>
              <strong>Flare Desk</strong>
              <button
                aria-label="New conversation"
                onClick={newChat}
                disabled={busy}
              >
                <Plus size={16} />
              </button>
              <button
                aria-label="Settings"
                onClick={openSettings}
                disabled={busy}
              >
                <Settings2 size={16} />
              </button>
            </div>
          )}
          <div className="workspace-name">
            Personal workspace <span>/</span>{" "}
            <strong>{active ? "Conversation" : "New conversation"}</strong>
          </div>
          <span className="local-badge">
            <span /> LOCAL FIRST
          </span>
        </header>
        {pairedLaptop && <PlaceSwitch place={place} onChange={setPlace} />}
        {place === "laptop" ? (
          <Companion />
        ) : (
          <>
            <div className="main-content" ref={scroller}>
              {!messages.length ? (
                <section className="welcome">
                  <div className="welcome-symbol">
                    <Flame size={37} strokeWidth={1.3} />
                    <span className="spark spark-one" />
                    <span className="spark spark-two" />
                  </div>
                  <div className="eyebrow">A CLEAR SPACE. A LITTLE SPARK.</div>
                  <h1>What’s on your mind?</h1>
                  {offerSetup ? (
                    <SetupChoices
                      onModel={() => setOnboarding(true)}
                      onServer={() => {
                        closeOnboarding();
                        setShowSettings(true);
                      }}
                      onSkip={closeOnboarding}
                    />
                  ) : (
                    <>
                      <p>
                        A thought to explore. A problem to untangle.
                        <br />
                        {isExtension
                          ? "Your own AI, alongside the web."
                          : isPhone
                            ? "Your own AI, right here on your phone."
                            : "Your own AI, right here on your desktop."}
                      </p>
                      {textOnPhone && (
                        <TextStart
                          onChoose={(action) => openText({ action })}
                        />
                      )}
                      <div className="suggestions">
                        {suggestions.map(
                          ({ icon: Icon, label, detail, prompt }) => (
                            <button
                              key={label}
                              onClick={() => {
                                setDraft(prompt);
                                textarea.current?.focus();
                              }}
                            >
                              <Icon size={20} />
                              <ArrowUpRight
                                className="suggestion-arrow"
                                size={15}
                              />
                              <strong>{label}</strong>
                              <span>{detail}</span>
                            </button>
                          ),
                        )}
                      </div>
                    </>
                  )}
                </section>
              ) : (
                <MessageList
                  conversationId={activeId}
                  messages={messages}
                  busy={busy || waiting}
                  scroller={scroller}
                  phones={host.snapshot?.phones}
                  approvals={approvals}
                  onSaveNote={
                    grantId && !busy && !waiting && !activeTask?.needsReview
                      ? openSaveNote
                      : undefined
                  }
                  onAskText={askText}
                  onReuseText={reuseText}
                />
              )}
            </div>
            <div className="composer-area">
              {isExtension && (
                <ContextAttachment
                  value={context}
                  onChange={setContext}
                  busy={busy}
                />
              )}
              {pendingApproval && (
                <ApprovalCard
                  approval={pendingApproval}
                  folder={grant?.label ?? "the shared folder"}
                  busy={busy}
                  onApprove={() => void decide("approve")}
                  onDeny={() => void decide("deny")}
                />
              )}
              {reviewTask && reviewLater !== reviewTask.id && (
                <ReviewCard
                  key={reviewTask.id}
                  task={reviewTask}
                  approval={host.snapshot?.approvals?.find(
                    (a) => a.taskId === reviewTask.id && a.state === "approved",
                  )}
                  phones={host.snapshot?.phones}
                  folder={
                    host.snapshot?.grants?.find(
                      (g) => g.id === reviewTask.grantId,
                    )?.label ?? "the shared folder"
                  }
                  sharedFolders={grants.map((g) => g.id).join()}
                  busy={busy}
                  onSettle={(outcome) => void settle(outcome)}
                  onLater={() => setReviewLater(reviewTask.id)}
                />
              )}
              {(error || taskError || storageError) && (
                <div role="alert" className="error-banner">
                  <span>{error || taskError || storageError}</span>
                  {error && (!problem.unsent || activeTask?.needsReview) ? (
                    <button onClick={() => setError("")}>Dismiss</button>
                  ) : (
                    (error || taskError) &&
                    !activeTask?.needsReview &&
                    !activeTask?.direct && (
                      <button
                        onClick={() =>
                          problem.unsent
                            ? send(
                                problem.unsent.retry,
                                draft.trim() ? draft : problem.unsent.text,
                              )
                            : send(true)
                        }
                        disabled={busy}
                      >
                        Retry
                      </button>
                    )
                  )}
                </div>
              )}
              {activeTask &&
                closedTwice(host.snapshot!.tasks, activeTask, settings) && (
                  <div role="note" className="closed-note">
                    <span>
                      Flare Desk closed during the last two replies from this
                      model. If you didn’t close it yourself, the model may need
                      more memory than this device has. You can still retry, or
                      choose a smaller model{isPhone ? "" : " or a server"} in
                      Settings.
                    </span>
                    <button onClick={() => setShowSettings(true)}>
                      Open Settings
                    </button>
                  </div>
                )}
              {activeTask && (
                <div className="task-status" aria-label="Task progress">
                  Task {activeTask.id.slice(0, 8)} ·{" "}
                  {activeTask.state === "completed" && messages.at(-1)?.cutOff
                    ? "stopped at the length limit"
                    : activeTask.state}{" "}
                  · Device {activeTask.ownerDevice.slice(0, 8)} · Attempt{" "}
                  {activeTask.attempt}
                  {activeTask.cancellation ===
                    "client-disconnected-backend-unconfirmed" && (
                    <span>
                      {" "}
                      · Request closed; backend cancellation unconfirmed.
                    </span>
                  )}
                  {activeTask.needsReview && (
                    <span> · Action outcome unknown; review required.</span>
                  )}
                  {reviewTask && reviewLater === reviewTask.id && (
                    <button onClick={() => setReviewLater(null)}>Review</button>
                  )}
                  {activeTask.review && (
                    <span>
                      {" "}
                      · You said the note was{" "}
                      {activeTask.review.outcome === "saved" ? "" : "not "}
                      saved.
                    </span>
                  )}
                  {waiting && <span> · Waiting for your decision above.</span>}
                  {!!activeTask.toolCallsUsed && (
                    <span>
                      {" "}
                      · {activeTask.toolCallsUsed}/{activeTask.budget.toolCalls}{" "}
                      tool calls
                    </span>
                  )}
                  {["interrupted", "cancelled"].includes(activeTask.state) &&
                    !taskError &&
                    !activeTask.needsReview &&
                    // "Save as note" is repeated from the answer, not by asking
                    // the question again.
                    !activeTask.direct && (
                      <button disabled={busy} onClick={() => void send(true)}>
                        Retry
                      </button>
                    )}
                </div>
              )}
              <form
                className="composer"
                onSubmit={(e) => {
                  e.preventDefault();
                  void send();
                }}
              >
                <textarea
                  ref={textarea}
                  aria-label="Message Flare"
                  placeholder={
                    waiting
                      ? "Approve or deny the proposed note to continue…"
                      : reviewTask
                        ? "Say whether the note was saved to continue…"
                        : askMail
                          ? "Ask about your mail: “What did Alex say about the invoice?”"
                          : grant
                            ? `Ask about the files in ${grant.label}…`
                            : ownText
                              ? "Ask about your text…"
                              : "Let’s start with a thought…"
                  }
                  disabled={waiting || !!reviewTask}
                  value={draft}
                  onChange={(e) => setDraft(e.target.value)}
                  onKeyDown={(e) => {
                    if (
                      e.key === "Enter" &&
                      !e.shiftKey &&
                      !e.nativeEvent.isComposing
                    ) {
                      e.preventDefault();
                      void send();
                    }
                  }}
                  rows={2}
                />
                <div className="composer-toolbar">
                  <button
                    type="button"
                    className="model-select"
                    onClick={() => setShowSettings(true)}
                    disabled={busy}
                  >
                    <Zap size={14} />
                    <span>{settings.model}</span>
                    <ChevronDown size={12} />
                  </button>
                  {mailAccount && (
                    <button
                      type="button"
                      className="mail-toggle"
                      aria-pressed={askMail}
                      title={`Answer from the mail of ${mailAccount}`}
                      disabled={busy || waiting}
                      onClick={() => setPickedMail(!askMail)}
                    >
                      <Mail size={13} aria-hidden="true" />
                      <span>Gmail</span>
                    </button>
                  )}
                  {desktopTools &&
                    !askMail &&
                    !usedMail &&
                    !ownText &&
                    (grant ? (
                      <span className="folder-chip" title={grant.root}>
                        <FolderOpen size={13} aria-hidden="true" />
                        <span>{grant.label}</span>
                        <button
                          type="button"
                          aria-label={`Stop sharing ${grant.label}`}
                          disabled={busy || waiting}
                          onClick={() => {
                            // A revoked grant drops out of the snapshot. Until
                            // then the folder is still shared, so keep showing it.
                            void desk
                              .revokeGrant(grant.id)
                              .catch((e) => setError(String(e)));
                          }}
                        >
                          <X size={12} />
                        </button>
                      </span>
                    ) : (
                      <button
                        type="button"
                        className="folder-share"
                        disabled={busy || waiting || choosingFolder}
                        onClick={() => void shareFolder()}
                      >
                        <FolderOpen size={13} aria-hidden="true" />
                        <span>Share folder</span>
                      </button>
                    ))}
                  <span className="composer-hint">
                    {runningTask
                      ? activeTask?.toolCallsUsed
                        ? "Working in your folder"
                        : "Generating on your device"
                      : toolsNote
                        ? toolsNote
                        : askMail
                          ? "Flare Desk searches your mail and can’t change it"
                          : grant
                            ? "Reads run in the folder; notes wait for approval"
                            : "Shift + Enter for a new line"}
                  </span>
                  {runningTask ? (
                    <button
                      type="button"
                      className="send"
                      aria-label="Stop response"
                      onClick={() => {
                        if (runningTask)
                          void desk
                            .cancel(runningTask.id)
                            .catch((e) => setError(String(e)));
                      }}
                    >
                      <Square size={15} fill="currentColor" />
                    </button>
                  ) : (
                    <button
                      type="submit"
                      className="send"
                      aria-label="Send message"
                      disabled={
                        busy || waiting || !!reviewTask || !draft.trim()
                      }
                    >
                      <ArrowUp size={19} />
                    </button>
                  )}
                </div>
              </form>
              <footer>
                <span>
                  <span className={`status-dot ${status}`} />
                  {onDevice
                    ? status === "online"
                      ? "Model runs on this device"
                      : "No model chosen"
                    : status === "online"
                      ? "Local server connected"
                      : status === "checking"
                        ? "Connecting to Flare…"
                        : status === "no-model"
                          ? "Local server has no model loaded"
                          : "Local server offline"}
                  {(status === "offline" || status === "no-model") && (
                    <button
                      onClick={() =>
                        onDevice && modelStore
                          ? setOnboarding(true)
                          : setShowSettings(true)
                      }
                    >
                      {onDevice ? "Choose a model" : "Set up Flare"}{" "}
                      <ArrowUpRight size={11} />
                    </button>
                  )}
                </span>
                <span>Made for your train of thought.</span>
              </footer>
            </div>
          </>
        )}
      </main>
      {onboarding && (
        <Onboarding
          settings={settings}
          isPhone={isPhone}
          onSkip={() => {
            closeOnboarding();
            setShowSettings(true);
          }}
          onFinish={(prompt) => {
            closeOnboarding();
            newChat();
            if (prompt) void send(false, prompt);
          }}
        />
      )}
      {textOpen && (
        <TextActionsDialog
          draft={textDraft}
          onDevice={onDevice}
          busy={busy}
          error={textError}
          capture={textCapture}
          onChange={changeText}
          onStart={() => void startText()}
          onClose={() => setTextOpen(false)}
        />
      )}
      {noteDraft && (
        <SaveNoteDialog
          draft={noteDraft.draft}
          error={noteError}
          busy={busy}
          onCancel={() => setNoteDraft(null)}
          onSave={(path, content) => void saveNote(path, content)}
        />
      )}
      {showSettings && (
        <SettingsDialog
          settings={settings}
          onGuide={() => {
            setShowSettings(false);
            setOnboarding(true);
          }}
          onPreviewAppearance={setPreviewAppearance}
          onTested={(endpoint, result) => showTested.current(endpoint, result)}
          onClose={() => {
            setPreviewAppearance(null);
            setShowSettings(false);
          }}
          onSave={(value) => {
            void desk
              .saveSettings(value)
              .catch((e) => setError(String(e)))
              .finally(() => setPreviewAppearance(null));
            setShowSettings(false);
          }}
        />
      )}
    </div>
  );
}

/** A new desktop user's two ways to start, when no Flare server answers. */
function SetupChoices({
  onModel,
  onServer,
  onSkip,
}: {
  onModel: () => void;
  onServer: () => void;
  onSkip: () => void;
}) {
  return (
    <section className="setup-choices" aria-labelledby="setup-choices-title">
      <h2 id="setup-choices-title">Choose where Flare runs</h2>
      <p>No Flare server answered on this computer.</p>
      <div className="suggestions">
        <button onClick={onModel}>
          <Monitor size={20} aria-hidden="true" />
          <strong>Run a model on this computer</strong>
          <span>Pick a model to download. No server needed.</span>
        </button>
        <button onClick={onServer}>
          <Server size={20} aria-hidden="true" />
          <strong>Connect to a Flare server</strong>
          <span>Use a server you run yourself.</span>
        </button>
      </div>
      <button className="setup-skip" onClick={onSkip}>
        Not now
      </button>
    </section>
  );
}

type ServerStatus = "checking" | "online" | "offline" | "no-model";
const serverStatus = (check: Promise<unknown>): Promise<ServerStatus> =>
  check.then(
    () => "online",
    (error) => (error instanceof NoModelError ? "no-model" : "offline"),
  );
const onboardingKey = "flare-desk-onboarding";
const noMessages: Message[] = [];
const appearanceOptions = [
  { value: "system", label: "System", icon: Monitor },
  { value: "light", label: "Light", icon: Sun },
  { value: "dark", label: "Dark", icon: Moon },
] as const;

function SettingsDialog({
  settings,
  onSave,
  onClose,
  onGuide,
  onPreviewAppearance,
  onTested,
}: {
  settings: Settings;
  onSave: (settings: Settings) => void;
  onClose: () => void;
  /** Reopens the guided model setup. */
  onGuide: () => void;
  onPreviewAppearance: (appearance: Appearance) => void;
  onTested: (endpoint: string, status: ServerStatus) => void;
}) {
  const [form, setForm] = useState(settings);
  const [result, setResult] = useState("");
  const [testing, setTesting] = useState(false);
  const [modelState, setModelState] = useState<ModelState>("idle");
  // Only the app can run models in-process; the browser panel has no choice.
  const onDevice = !!nativeModels && form.runtime === "native";
  const onModelState = useCallback(
    (state: ModelState) => setModelState(state),
    [],
  );
  const [models, setModels] = useState<string[]>([]);
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  async function testConnection() {
    setTesting(true);
    setResult("");
    try {
      const endpoint = normalizeEndpoint(form.endpoint);
      const checked = checkServer(endpoint);
      void serverStatus(checked).then((status) => onTested(endpoint, status));
      const available = await checked;
      setModels(available);
      setForm((prev) => ({
        ...prev,
        model: available.includes(prev.model) ? prev.model : available[0],
      }));
      setResult(
        "Connected. A model is advertised; send a message to verify inference.",
      );
    } catch (e) {
      setResult(e instanceof Error ? e.message : "Connection failed.");
    } finally {
      setTesting(false);
    }
  }
  return (
    <dialog
      ref={dialog}
      onCancel={onClose}
      onClick={(e) => {
        if (e.target === dialog.current) onClose();
      }}
    >
      <form
        onSubmit={async (e) => {
          e.preventDefault();
          try {
            const endpoint = normalizeEndpoint(form.endpoint);
            const model = onDevice
              ? ((await catalogName(form.modelPath)) ??
                (fileName(form.modelPath).replace(/\.gguf$/i, "") ||
                  form.model))
              : form.model.trim();
            onSave({ ...form, endpoint, model });
          } catch (error) {
            setResult(
              error instanceof Error ? error.message : "Invalid endpoint.",
            );
          }
        }}
      >
        <div className="dialog-heading">
          <div>
            <span className="eyebrow">YOUR LOCAL SETUP</span>
            <h2>A home for your AI.</h2>
          </div>
          <button
            type="button"
            className="icon-button"
            aria-label="Close settings"
            onClick={onClose}
          >
            <X size={20} />
          </button>
        </div>
        {nativeModels && (
          <fieldset className="runtime-choice">
            <legend>Where Flare runs</legend>
            <label>
              <input
                type="radio"
                name="runtime"
                checked={onDevice}
                onChange={() => setForm({ ...form, runtime: "native" })}
              />
              <span>
                <strong>On this device</strong>
                <small>Runs a model inside the app. No server needed.</small>
              </span>
            </label>
            <label>
              <input
                type="radio"
                name="runtime"
                checked={!onDevice}
                onChange={() => setForm({ ...form, runtime: "http" })}
              />
              <span>
                <strong>Local server</strong>
                <small>Connects to a Flare server on this device.</small>
              </span>
            </label>
          </fieldset>
        )}
        <p className="dialog-intro">
          {onDevice
            ? "Download a model once and Flare runs it right here. "
            : "Connect Flare Desk to a Flare server running on this device. "}
          Conversations are saved here, in this app.
        </p>
        {onDevice ? (
          <>
            {modelStore && (
              <ModelManager
                settings={settings}
                onActivated={(saved) =>
                  setForm((prev) => ({
                    ...prev,
                    runtime: "native",
                    model: saved.model,
                    modelPath: saved.modelPath,
                    tokenizerPath: saved.tokenizerPath,
                  }))
                }
              />
            )}
            {modelStore && !settings.modelPath && (
              <button type="button" className="guide-link" onClick={onGuide}>
                Open guided setup <ArrowUpRight size={12} />
              </button>
            )}
            <details>
              <summary>Use your own model file</summary>
              <NativeModelFields
                form={form}
                onChange={(paths) => setForm((prev) => ({ ...prev, ...paths }))}
                onState={onModelState}
              />
            </details>
          </>
        ) : (
          <>
            <label>
              Server address
              <input
                autoFocus
                required
                value={form.endpoint}
                onChange={(e) => {
                  setForm({ ...form, endpoint: e.target.value });
                  setResult("");
                  setModels([]);
                }}
              />
            </label>
            <div className="connection-test">
              <button type="button" onClick={testConnection} disabled={testing}>
                {testing ? "Checking…" : "Test connection"}
              </button>
              <span role="status">{result}</span>
            </div>
            <label>
              Model
              <input
                required
                list="models"
                value={form.model}
                onChange={(e) => setForm({ ...form, model: e.target.value })}
              />
              <datalist id="models">
                {models.map((model) => (
                  <option key={model}>{model}</option>
                ))}
              </datalist>
            </label>
          </>
        )}
        {desktopTools && <SharedFolders />}
        {gmail && <GmailAccount />}
        {pairedPhones && <PairedPhones />}
        <fieldset className="appearance-choice">
          <legend>Appearance</legend>
          <div className="segmented">
            {appearanceOptions.map(({ value, label, icon: Icon }) => (
              <label key={value}>
                <input
                  type="radio"
                  name="appearance"
                  value={value}
                  checked={parseAppearance(form.appearance) === value}
                  onChange={() => {
                    setForm((prev) => ({ ...prev, appearance: value }));
                    onPreviewAppearance(value);
                  }}
                />
                <Icon size={14} aria-hidden="true" />
                {label}
              </label>
            ))}
          </div>
        </fieldset>
        <label>
          Instructions for Flare
          <textarea
            rows={3}
            value={form.systemPrompt}
            onChange={(e) => setForm({ ...form, systemPrompt: e.target.value })}
          />
        </label>
        {historyFiles && <YourData />}
        {!onDevice && (
          <details>
            <summary>Start your Flare server</summary>
            <p>From your flarellm checkout, run:</p>
            <code>
              cargo run --release -p flarellm-server --bin flare-server --
              --host 127.0.0.1 --port 8080 --model /path/to/model.gguf
            </code>
            <p>The server must have a model loaded before you can chat.</p>
          </details>
        )}
        {phoneControl && (
          <details className="phone-dev-section">
            <summary>Phone control (developer preview)</summary>
            <p>
              Reads the screen and taps through an accessibility service you
              turn on. Nothing here is available to the model yet.
            </p>
            <PhoneDev />
          </details>
        )}
        <div className="dialog-footer">
          <span>
            <ShieldCheck size={14} /> This device only
          </span>
          <button
            className="primary"
            type="submit"
            disabled={
              onDevice
                ? modelState === "busy" ||
                  modelState === "error" ||
                  !form.modelPath ||
                  !form.tokenizerPath
                : testing || !form.model.trim()
            }
          >
            <Check size={16} /> Save settings
          </button>
        </div>
      </form>
    </dialog>
  );
}
