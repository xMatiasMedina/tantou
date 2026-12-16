import { Button, Spinner, Tooltip } from "@fluentui/react-components";
import { ArrowUp16Filled, Broom20Regular, Dismiss12Regular, Dismiss20Regular, ErrorCircle16Filled, Settings20Regular, Sparkle20Regular, Stop16Filled } from "@fluentui/react-icons";
import { useEffect, useRef, useState } from "react";
import { controller } from "../actions";
import { ask, clearConversation, dropQuote, stop, syncDocument, toggleAssistant, useAssistant, visibleText, type ChatEntry, type Quote } from "../ai/assistant";
import { Markdown } from "../ai/markdown";
import { useStore } from "../store";
import { openSettings } from "../ui-bridge";

const SUGGESTIONS = ["Summarize this document", "List the dates, amounts and names in it", "Add today's date at the top of the first page"];

const goTo = (page: number) => {
  const count = controller.document?.numPages ?? 0;
  if (page >= 1 && page <= count) controller.goToPage(page);
};

/** The selected text a question is about; clicking it goes to its page. */
function QuoteBlock({ quote, onRemove }: { quote: Quote; onRemove?: () => void }) {
  const { page } = quote;
  return (
    <div className="quote">
      <button type="button" className="quote-body" title={page ? `Go to page ${page}` : undefined} disabled={!page} onClick={() => page && goTo(page)}>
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

function Entry({ entry }: { entry: ChatEntry }) {
  switch (entry.kind) {
    case "user":
      return (
        <div className="chat-user">
          {entry.quote && <QuoteBlock quote={entry.quote} />}
          {entry.text}
        </div>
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
          <Markdown text={text} goTo={goTo} />
        </div>
      ) : (
        <div className="chat-thinking" aria-live="polite">
          <Spinner size="extra-tiny" /> Thinking…
        </div>
      );
    }
  }
}

export function AssistantPanel() {
  const entries = useAssistant((s) => s.entries);
  const busy = useAssistant((s) => s.busy);
  const settings = useAssistant((s) => s.settings);
  const agent = useAssistant((s) => s.agent);
  const quote = useAssistant((s) => s.quote);
  const subscription = agent?.mode === "subscription" ? agent.providers.find((p) => p.id === agent.provider) : undefined;
  const docPath = useStore((s) => s.doc?.path);
  const [draft, setDraft] = useState("");
  const logRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);

  useEffect(() => syncDocument(), [docPath]);
  useEffect(() => inputRef.current?.focus(), []);
  // "Ask AI": ready to type. Waits for the closing menu to let go of the focus.
  useEffect(() => {
    if (!quote) return;
    const timer = setTimeout(() => inputRef.current?.focus(), 60);
    return () => clearTimeout(timer);
  }, [quote]);

  // Follow the conversation while it grows, unless the user scrolled up to read.
  const pinned = useRef(true);
  useEffect(() => {
    const log = logRef.current;
    if (log && pinned.current) log.scrollTop = log.scrollHeight;
  }, [entries]);

  // A new install has no service yet: point to Settings instead of failing on the first question.
  const needsSignIn = subscription !== undefined && !subscription.signedIn;
  const needsSetup = needsSignIn || (!subscription && settings !== null && (!settings.baseUrl.trim() || !settings.model.trim()));
  const needsKey = !subscription && settings !== null && !needsSetup && !settings.hasKey;
  const modelLabel = subscription ? subscription.name : settings?.model;

  const send = (text: string) => {
    if (!text.trim() || busy || needsSetup) return;
    setDraft("");
    pinned.current = true;
    void ask(text);
  };

  return (
    <aside className="assistant" aria-label="Assistant">
      <header className="assistant-head">
        <Sparkle20Regular className="assistant-mark" />
        <div className="assistant-title">
          <span>Assistant</span>
          {modelLabel && <span className="assistant-model">{modelLabel}</span>}
        </div>
        <Tooltip content="New conversation" relationship="label" withArrow>
          <Button appearance="subtle" size="small" icon={<Broom20Regular />} onClick={clearConversation} disabled={!entries.length} />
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
            <p className="assistant-empty-title">Ask about this PDF, or ask for a change.</p>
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
              {SUGGESTIONS.map((s) => (
                <button key={s} type="button" className="suggestion" onClick={() => send(s)} disabled={busy || needsSetup}>
                  {s}
                </button>
              ))}
            </div>
          </div>
        ) : (
          entries.map((entry) => <Entry key={entry.id} entry={entry} />)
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
