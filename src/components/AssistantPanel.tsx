import { Button, Spinner, Tooltip } from "@fluentui/react-components";
import { Add20Regular, ArrowUp16Filled, Dismiss12Regular, Dismiss20Regular, ErrorCircle16Filled, Settings20Regular, Sparkle20Regular, Stop16Filled } from "@fluentui/react-icons";
import { memo, useEffect, useRef } from "react";
import { controller } from "../actions";
import { activeChat, ask, dropQuote, newChat, setDraft, stop, toggleAssistant, useAssistant, visibleText, type ChatEntry, type Quote } from "../ai/assistant";
import { Markdown } from "../ai/markdown";
import { labelOf, openDocuments, samePath } from "../ai/openDocuments";
import { useStore } from "../store";
import { addTab, focusDocument, useTabs } from "../tabs";
import { openSettings } from "../ui-bridge";
import { useAssistantWidth } from "./AssistantResizer";
import { ChatSwitcher } from "./ChatSwitcher";

const SEVERAL = "Compare the open PDFs: what matches and what differs?";
const SUGGESTIONS = ["Summarize this document", "List the dates, amounts and names in it", "Add today's date at the top of the first page"];

const settled = () => new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve())));

/** Goes to a page of `path`, bringing that PDF into focus (or opening it again) first. */
async function goTo(page: number, path: string | null | undefined): Promise<void> {
  if (path && !samePath(path, useStore.getState().doc?.path)) {
    if (!(await focusDocument(path))) await addTab(path, true);
    if (!samePath(path, useStore.getState().doc?.path)) return;
    // The tab comes back to where it was first; then the page.
    await settled();
  }
  const count = controller.document?.numPages ?? 0;
  if (page >= 1 && page <= count) controller.goToPage(page);
}

/** The open PDF named right before a page mention, as in "(Report.pdf, page 3)". */
function namedBefore(before: string): string | null {
  const text = before.slice(-200).toLowerCase();
  let best: { path: string; end: number } | null = null;
  for (const doc of openDocuments()) {
    for (const name of [doc.label, doc.label.replace(/\.pdf$/i, "")]) {
      const at = text.lastIndexOf(name.toLowerCase());
      const end = at + name.length;
      if (at >= 0 && end > (best?.end ?? 0)) best = { path: doc.path, end };
    }
  }
  // Only when nothing but punctuation and page numbers stands between the name and the mention.
  return best && /^[\s.,:;()"'*`–-]*(pdf[\s,"'*`]*)?((pages?|p\.)?\s*\d+\s*(,|and|&)\s*)*$/i.test(text.slice(best.end)) ? best.path : null;
}

/** The selected text a question is about; clicking it goes to its page. */
function QuoteBlock({ quote, onRemove }: { quote: Quote; onRemove?: () => void }) {
  const { page } = quote;
  return (
    <div className="quote">
      <button type="button" className="quote-body" title={page ? `Go to page ${page}` : undefined} disabled={!page} onClick={() => page && void goTo(page, quote.path)}>
        <span className="quote-page">{page ? `Selected text, page ${page}` : "Selected text"}</span>
        <span className="quote-text">{quote.text}</span>
      </button>
      {onRemove && (
        <button type="button" className="quote-remove" aria-label="Remove the selected text" onClick={onRemove}>
          <Dismiss12Regular />
        </button>
      )}
    </div>
  );
}

/** Memoized: typing in the message field must not draw a long chat again. */
const Entry = memo(function Entry({ entry, about }: { entry: ChatEntry; about?: string }) {
  switch (entry.kind) {
    case "user":
      return (
        <>
          {about && <div className="chat-about">{about}</div>}
          <div className="chat-user">
            {entry.quote && <QuoteBlock quote={entry.quote} />}
            {entry.text}
          </div>
        </>
      );
    case "activity":
      return <div className={`chat-activity${entry.failed ? " failed" : ""}`}>{entry.text}</div>;
    case "error":
      return (
        <div className="chat-error" role="alert">
          <ErrorCircle16Filled />
          <span>{entry.text}</span>
        </div>
      );
    default: {
      const text = visibleText(entry.text);
      return text ? (
        <div className="chat-answer">
          <Markdown text={text} goTo={(page, before) => void goTo(page, namedBefore(before) ?? entry.path)} />
        </div>
      ) : (
        <div className="chat-thinking" aria-live="polite">
          <Spinner size="extra-tiny" /> Thinking…
        </div>
      );
    }
  }
});

export function AssistantPanel() {
  const { id: chatId, entries, busy, quote, draft } = useAssistant(activeChat);
  const several = useTabs((s) => s.tabs.length > 1);
  const { width, handle } = useAssistantWidth();
  const settings = useAssistant((s) => s.settings);
  const agent = useAssistant((s) => s.agent);
  const subscription = agent?.mode === "subscription" ? agent.providers.find((p) => p.id === agent.provider) : undefined;
  const logRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);

  // Opened, another chat or "Ask AI": ready to type. Waits for a closing menu to let go of the focus.
  useEffect(() => {
    const timer = setTimeout(() => inputRef.current?.focus(), 60);
    return () => clearTimeout(timer);
  }, [quote, chatId]);

  // Follow the conversation while it grows, unless the user scrolled up to read.
  const pinned = useRef(true);
  useEffect(() => {
    const log = logRef.current;
    if (log && pinned.current) log.scrollTop = log.scrollHeight;
  }, [entries]);
  useEffect(() => {
    pinned.current = true;
    const log = logRef.current;
    if (log) log.scrollTop = log.scrollHeight;
  }, [chatId]);

  // A new install has no service yet: point to Settings instead of failing on the first question.
  const needsSignIn = subscription !== undefined && !subscription.signedIn;
  const needsSetup = needsSignIn || (!subscription && settings !== null && (!settings.baseUrl.trim() || !settings.model.trim()));
  const needsKey = !subscription && settings !== null && !needsSetup && !settings.hasKey;
  const modelLabel = subscription ? subscription.name : settings?.model;

  const send = (text: string) => {
    if (!text.trim() || busy || needsSetup) return;
    pinned.current = true;
    void ask(text);
  };

  return (
    <aside className="assistant" aria-label="Assistant" style={{ width }}>
      {handle}
      <header className="assistant-head">
        <Sparkle20Regular className="assistant-mark" />
        <ChatSwitcher detail={modelLabel} />
        <Tooltip content="New chat" relationship="label" withArrow>
          <Button appearance="subtle" size="small" icon={<Add20Regular />} onClick={newChat} disabled={!entries.length} />
        </Tooltip>
        <Tooltip content="AI settings" relationship="label" withArrow>
          <Button appearance="subtle" size="small" icon={<Settings20Regular />} onClick={openSettings} />
        </Tooltip>
        <Tooltip content="Close" relationship="label" withArrow>
          <Button appearance="subtle" size="small" icon={<Dismiss20Regular />} onClick={() => toggleAssistant(false)} />
        </Tooltip>
      </header>

      <div
        ref={logRef}
        className="assistant-log"
        onScroll={(e) => {
          const el = e.currentTarget;
          pinned.current = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
        }}
      >
        {entries.length === 0 ? (
          <div className="assistant-empty">
            <p className="assistant-empty-title">{several ? "Ask about any of the open PDFs, or ask for a change." : "Ask about this PDF, or ask for a change."}</p>
            <p className="assistant-empty-text">Changes appear as unsaved edits until you save.</p>
            {needsSignIn && (
              <p className="assistant-empty-text">
                To start, sign in to {subscription?.name} in{" "}
                <button type="button" className="page-link" onClick={openSettings}>
                  Settings
                </button>
                .
              </p>
            )}
            {needsSetup && !needsSignIn && (
              <p className="assistant-empty-text">
                To start, connect an AI service in{" "}
                <button type="button" className="page-link" onClick={openSettings}>
                  Settings
                </button>
                .
              </p>
            )}
            {needsKey && (
              <p className="assistant-empty-text">
                No API key saved. If the service needs one, add it in{" "}
                <button type="button" className="page-link" onClick={openSettings}>
                  Settings
                </button>
                .
              </p>
            )}
            <div className="assistant-suggestions">
              {(several ? [SUGGESTIONS[0], SEVERAL, ...SUGGESTIONS.slice(1)] : SUGGESTIONS).map((s) => (
                <button key={s} type="button" className="suggestion" onClick={() => send(s)} disabled={busy || needsSetup}>
                  {s}
                </button>
              ))}
            </div>
          </div>
        ) : (
          entries.map((entry) => {
            // Names the PDF a question was about whenever it isn't the one before's.
            const questions = entry.kind === "user" ? entries.slice(0, entries.indexOf(entry) + 1).filter((e) => e.kind === "user") : [];
            const before = questions.at(-2);
            const about = entry.path && (before ? !samePath(before.path, entry.path) : several) ? labelOf(entry.path) : undefined;
            return <Entry key={entry.id} entry={entry} about={about} />;
          })
        )}
      </div>

      <form
        className="assistant-input"
        onSubmit={(e) => {
          e.preventDefault();
          send(draft);
        }}
      >
        {quote && <QuoteBlock quote={quote} onRemove={dropQuote} />}
        {/* One field: the text on top, the button inside it. A click anywhere in it types. */}
        <div
          className="composer"
          onMouseDown={(e) => {
            if (e.target !== e.currentTarget) return;
            e.preventDefault();
            inputRef.current?.focus();
          }}
        >
          <textarea
            ref={inputRef}
            rows={1}
            value={draft}
            placeholder={quote ? "Ask about this text" : "Ask, or describe a change"}
            aria-label="Message to the assistant"
            onChange={(e) => setDraft(e.target.value)}
            onKeyDown={(e) => {
              // Enter sends, Shift+Enter adds a line. Other keys go on to the app's
              // shortcuts, which leave typing keys to text boxes but still save on Ctrl+S.
              if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
                e.preventDefault();
                send(draft);
              }
            }}
          />
          {busy ? (
            <Tooltip content="Stop" relationship="label" withArrow>
              <Button className="composer-button" shape="circular" size="small" icon={<Stop16Filled />} onClick={stop} />
            </Tooltip>
          ) : (
            <Tooltip content="Send (Enter)" relationship="label" withArrow>
              <Button className="composer-button" appearance="primary" shape="circular" size="small" icon={<ArrowUp16Filled />} type="submit" disabled={!draft.trim() || needsSetup} />
            </Tooltip>
          )}
        </div>
      </form>
    </aside>
  );
}
