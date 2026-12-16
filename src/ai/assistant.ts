// The assistant: a conversation about the open PDF. Each turn sends the
// question with the document's text (rebuilt every turn, so page changes are
// seen), streams the answer, and runs any tools the model asks for until it
// answers in words. The Rust side does the HTTP; the key never reaches here.
import { create } from "zustand";
import { controller } from "../actions";
import { backend, errorMessage, type AgentEvent, type AgentStatus, type AiMessage, type AiModel, type AiSettings } from "../backend";
import { useStore } from "../store";
import { documentPages } from "./documentText";
import { formFieldCount } from "./formFields";
import { buildSystemPrompt, CHARS_PER_TOKEN, DEFAULT_CONTEXT, DOCUMENT_SHARE } from "./prompt";
import { runTool, TOOL_DEFS } from "./tools";

/** Text selected in the document that a question is about. */
export interface Quote {
  text: string;
  /** Page it starts on, from 1; null when unknown. */
  page: number | null;
}

export interface ChatEntry {
  id: string;
  kind: "user" | "assistant" | "activity" | "error";
  text: string;
  /** The selected text a user's question is about. */
  quote?: Quote;
  /** Assistant entry still waiting for its first words. */
  thinking?: boolean;
  failed?: boolean;
}

interface AssistantState {
  open: boolean;
  settings: AiSettings | null;
  /** API or subscription, and where each subscription provider stands. */
  agent: AgentStatus | null;
  /** Context length of the configured model, when the service says. */
  contextLength: number | null;
  entries: ChatEntry[];
  busy: boolean;
  /** Selected text attached to the next question ("Ask AI" in the right-click menu). */
  quote: Quote | null;
  /** The document this conversation is about. */
  docPath: string | null;
}

export const useAssistant = create<AssistantState>()(() => ({
  open: false,
  settings: null,
  agent: null,
  contextLength: null,
  entries: [],
  busy: false,
  quote: null,
  docPath: null,
}));

/** The conversation as sent to the model (no system message: that is rebuilt each turn). */
let history: AiMessage[] = [];
let requestId: string | null = null;
/** Whether the running request is a subscription agent's (stopped with `agentCancel`). */
let requestIsAgent = false;
/** The subscription agent's session for this conversation. */
let conversation = crypto.randomUUID();
/** Subscription agents have large windows (200k tokens and more). */
const AGENT_CONTEXT = 200_000;
let stopped = false;
/**
 * Which conversation is current. Starting over bumps it, so an answer still
 * winding down from the old one can't write into the new one.
 */
let epoch = 0;

const MAX_ROUNDS = 8;

let counter = 0;
const entryId = () => `entry-${Date.now().toString(36)}-${(counter++).toString(36)}`;

function push(entry: Omit<ChatEntry, "id">): string {
  const id = entryId();
  useAssistant.setState((s) => ({ entries: [...s.entries, { id, ...entry }] }));
  return id;
}

function patch(id: string, change: Partial<ChatEntry> | ((entry: ChatEntry) => Partial<ChatEntry>)): void {
  useAssistant.setState((s) => ({
    entries: s.entries.map((e) => (e.id === id ? { ...e, ...(typeof change === "function" ? change(e) : change) } : e)),
  }));
}

function dropEntry(id: string): void {
  useAssistant.setState((s) => ({ entries: s.entries.filter((e) => e.id !== id) }));
}

/**
 * The answer without the reasoning some models write inline as <think>…</think>
 * (services that stream reasoning separately never put it here). An unclosed
 * block is reasoning still in progress.
 */
export function visibleText(text: string): string {
  return text.replace(/<think>[\s\S]*?(?:<\/think>|$)/g, "").trim();
}

/** True when the assistant uses a subscription provider's agent. */
export const usesAgent = () => useAssistant.getState().agent?.mode === "subscription";

export async function refreshAiSettings(): Promise<void> {
  void backend
    .agentGetStatus()
    .then((agent) => useAssistant.setState({ agent }))
    .catch(() => useAssistant.setState({ agent: null }));
  try {
    const settings = await backend.aiGetSettings();
    useAssistant.setState({ settings });
    // The context length only sizes how much text is sent; without it a safe default is used.
    const models: AiModel[] = settings.baseUrl ? await backend.aiListModels(settings.baseUrl, null).catch(() => []) : [];
    useAssistant.setState({ contextLength: models.find((m) => m.id === settings.model)?.contextLength ?? null });
  } catch {
    useAssistant.setState({ settings: null, contextLength: null });
  }
}

export function toggleAssistant(open = !useAssistant.getState().open): void {
  useAssistant.setState({ open });
  if (open) {
    syncDocument();
    if (!useAssistant.getState().settings || !useAssistant.getState().agent) void refreshAiSettings();
  }
}

/** Longest selection sent with a question; the model can read the rest in the document. */
const MAX_QUOTE = 12_000;

/** Opens the assistant with the selected text attached to the next question. */
export function askAbout(text: string, page: number | null): void {
  const clean = text.trim();
  if (!clean) return;
  toggleAssistant(true);
  useAssistant.setState({ quote: { text: clean.slice(0, MAX_QUOTE), page } });
}

export const dropQuote = () => useAssistant.setState({ quote: null });

/** The question as the model gets it, with the text it is about. */
function withQuote(question: string, quote: Quote | null): string {
  if (!quote) return question;
  const where = quote.page ? ` on page ${quote.page}` : "";
  return `I selected this text${where} of the document:\n\n<selection>\n${quote.text}\n</selection>\n\n${question}`;
}

/** Starts over when the window now shows a different document. */
export function syncDocument(): void {
  const path = useStore.getState().doc?.path ?? null;
  if (path !== useAssistant.getState().docPath) startOver(path);
}

export function clearConversation(): void {
  startOver(useAssistant.getState().docPath);
}

function startOver(docPath: string | null): void {
  stop();
  epoch++;
  requestId = null;
  history = [];
  void backend.agentEndConversation(conversation).catch(() => undefined);
  conversation = crypto.randomUUID();
  useAssistant.setState({ entries: [], docPath, busy: false, quote: null });
}

function cancelRequest(id: string): Promise<void> {
  return (requestIsAgent ? backend.agentCancel(id) : backend.aiCancel(id)).catch(() => undefined);
}

export function stop(): void {
  if (!requestId) return;
  stopped = true;
  void cancelRequest(requestId);
}

/** Stops a running answer and waits until the backend has the stop: for a window about to close. */
export async function stopBeforeClose(): Promise<void> {
  if (!requestId) return;
  stopped = true;
  await cancelRequest(requestId);
}

// The conversation belongs to the document on screen. Opening another one or
// going back to the hub stops it and starts over; saving, even under a new
// name, is the same document (only Save changes `doc` without resetting edits).
useStore.subscribe((s, prev) => {
  if (s.doc === prev.doc) return;
  if (s.doc && prev.doc && s.items === prev.items) {
    if (useAssistant.getState().docPath === prev.doc.path) useAssistant.setState({ docPath: s.doc.path });
    return;
  }
  startOver(s.doc?.path ?? null);
});

async function systemPrompt(contextLength = useAssistant.getState().contextLength): Promise<string> {
  const s = useStore.getState();
  return buildSystemPrompt({
    name: s.doc?.name ?? "the document",
    currentPage: s.currentPage,
    pages: await documentPages(),
    contextLength,
    today: new Date(),
    formFields: await formFieldCount(),
  });
}

/** Keeps the conversation inside the model's window by dropping the oldest whole turns. */
function trimHistory(): void {
  const limit = (useAssistant.getState().contextLength ?? DEFAULT_CONTEXT) * (1 - DOCUMENT_SHARE) * CHARS_PER_TOKEN * 0.8;
  const size = () => history.reduce((n, m) => n + (m.content?.length ?? 0) + (m.toolCalls?.reduce((k, c) => k + c.arguments.length, 0) ?? 0), 0);
  while (size() > limit) {
    const nextTurn = history.findIndex((m, i) => i > 0 && m.role === "user");
    if (nextTurn <= 0) break;
    history = history.slice(nextTurn);
  }
}

/**
 * A turn that broke off between a tool request and its results would leave
 * calls without answers, which services reject on the next request: answer
 * each with "not run".
 */
function answerUnansweredCalls(): void {
  const index = history.findLastIndex((m) => m.role === "assistant" && m.toolCalls?.length);
  if (index < 0) return;
  const answered = new Set(history.slice(index + 1).map((m) => m.toolCallId));
  for (const call of history[index].toolCalls ?? []) {
    if (!answered.has(call.id)) history.push({ role: "tool", toolCallId: call.id, content: JSON.stringify({ ok: false, error: "Not run: the user stopped the reply." }) });
  }
}

export async function ask(question: string): Promise<void> {
  const text = question.trim();
  if (!text || useAssistant.getState().busy || !controller.document) return;
  syncDocument();
  if (!useAssistant.getState().settings || !useAssistant.getState().agent) await refreshAiSettings();
  const quote = useAssistant.getState().quote;
  dropQuote();
  if (usesAgent()) return askAgent(text, quote);
  requestIsAgent = false;
  const mine = epoch;
  const current = () => mine === epoch;
  useAssistant.setState({ busy: true });
  stopped = false;
  push({ kind: "user", text, quote: quote ?? undefined });
  history.push({ role: "user", content: withQuote(text, quote) });
  trimHistory();
  try {
    for (let round = 0; round < MAX_ROUNDS; round++) {
      const answerId = push({ kind: "assistant", text: "", thinking: true });
      requestId = crypto.randomUUID();
      // Streamed words are flushed once per frame instead of once per token.
      let pending = "";
      let frame = 0;
      // Tauri can deliver a streamed piece after the reply itself, whose text is
      // already complete: anything that late is ignored.
      let done = false;
      const flush = () => {
        frame = 0;
        if (!pending || done) return;
        const chunk = pending;
        pending = "";
        patch(answerId, (e) => ({ text: e.text + chunk, thinking: false }));
      };
      const reply = await backend.aiChat(requestId, [{ role: "system", content: await systemPrompt() }, ...history], TOOL_DEFS, (event) => {
        if (done || event.kind !== "text") return;
        pending += event.delta;
        if (!frame) frame = requestAnimationFrame(flush);
      });
      done = true;
      cancelAnimationFrame(frame);
      if (!current()) return;
      requestId = null;
      // Reasoning stays out of the history: models are trained without their old thoughts.
      const content = visibleText(reply.content);
      history.push({ role: "assistant", content: content || null, toolCalls: reply.toolCalls.length ? reply.toolCalls : undefined });
      if (content) patch(answerId, { text: content, thinking: false });
      else dropEntry(answerId);
      if (!reply.toolCalls.length) {
        if (!content) push({ kind: "error", text: "The AI service sent an empty answer." });
        return;
      }
      for (const call of reply.toolCalls) {
        if (stopped) throw new Error("Stopped.");
        if (!current()) return;
        const outcome = await runTool(call);
        if (!current()) return;
        push({ kind: "activity", text: outcome.summary, failed: outcome.failed });
        history.push({ role: "tool", toolCallId: call.id, content: JSON.stringify(outcome.data) });
      }
    }
    push({ kind: "error", text: "Stopped after several steps without a final answer. Ask again to continue." });
  } catch (error) {
    if (!current()) return;
    // Drop an answer bubble that never got past thinking; keep any words it got.
    useAssistant.setState((s) => ({
      entries: s.entries.filter((e) => !(e.kind === "assistant" && !visibleText(e.text))),
    }));
    if (stopped) push({ kind: "activity", text: "Stopped" });
    else push({ kind: "error", text: errorMessage(error) });
    answerUnansweredCalls();
  } finally {
    if (current()) {
      requestId = null;
      stopped = false;
      useAssistant.setState({ busy: false });
    }
  }
}

/**
 * The instructions and document for a new agent session. A session that
 * starts mid-conversation (the agent stopped while idle) also gets what was
 * said so far, so the conversation carries on.
 */
async function agentContext(): Promise<string> {
  const base = await systemPrompt(AGENT_CONTEXT);
  const tools = "Your tools may be listed with a prefix, such as mcp__tantou__read_pages for read_pages. Use only these tools: you can't run commands or open files on this computer.";
  const said = history
    .filter((m) => (m.role === "user" || m.role === "assistant") && m.content)
    .map((m) => `${m.role === "user" ? "User" : "Assistant"}: ${m.content}`)
    .join("\n\n")
    .slice(-20_000);
  return [base, tools, said ? `The conversation so far:\n\n${said}` : ""].filter(Boolean).join("\n\n");
}

/** One question to the subscription provider's agent, which runs its own tool loop. */
async function askAgent(text: string, quote: Quote | null): Promise<void> {
  const mine = epoch;
  const current = () => mine === epoch;
  useAssistant.setState({ busy: true });
  stopped = false;
  requestIsAgent = true;
  push({ kind: "user", text, quote: quote ?? undefined });
  const context = await agentContext();
  const prompt = withQuote(text, quote);
  history.push({ role: "user", content: prompt });
  // Words go into the newest answer bubble; tool activity closes it, and the
  // words after it start a new one, so the log reads in order.
  let answerId = push({ kind: "assistant", text: "", thinking: true });
  let pending = "";
  let frame = 0;
  let done = false;
  const flush = () => {
    frame = 0;
    if (!pending || done || !current()) return;
    const chunk = pending;
    pending = "";
    patch(answerId, (e) => ({ text: e.text + chunk, thinking: false }));
  };
  const closeBubble = () => {
    flush();
    const entry = useAssistant.getState().entries.find((e) => e.id === answerId);
    if (entry && !visibleText(entry.text)) dropEntry(answerId);
  };
  const note = (entry: Omit<ChatEntry, "id">) => {
    if (!current()) return;
    closeBubble();
    push(entry);
    answerId = push({ kind: "assistant", text: "", thinking: true });
  };
  const onEvent = (event: AgentEvent) => {
    if (done || !current()) return;
    switch (event.kind) {
      case "text":
        pending += event.delta;
        if (!frame) frame = requestAnimationFrame(flush);
        break;
      case "activity":
      case "status":
        note({ kind: "activity", text: event.text });
        break;
      case "toolCall":
        void runTool({ id: event.callId, name: event.name, arguments: event.arguments }).then((outcome) => {
          note({ kind: "activity", text: outcome.summary, failed: outcome.failed });
          void backend.agentToolResult(event.callId, !outcome.failed, JSON.stringify(outcome.data));
        });
        break;
      case "url":
        break;
    }
  };
  requestId = crypto.randomUUID();
  try {
    const answer = await backend.agentPrompt(requestId, conversation, context, prompt, TOOL_DEFS, onEvent);
    flush();
    done = true;
    cancelAnimationFrame(frame);
    if (!current()) return;
    const content = visibleText(answer);
    history.push({ role: "assistant", content: content || null });
    closeBubble();
    if (!content) push({ kind: "error", text: "The AI sent an empty answer." });
  } catch (error) {
    done = true;
    cancelAnimationFrame(frame);
    if (!current()) return;
    useAssistant.setState((s) => ({
      entries: s.entries.filter((e) => !(e.kind === "assistant" && !visibleText(e.text))),
    }));
    if (stopped) push({ kind: "activity", text: "Stopped" });
    else push({ kind: "error", text: errorMessage(error) });
    // A failed sign-in shows in Settings and in the panel.
    void refreshAiSettings();
  } finally {
    if (current()) {
      requestId = null;
      stopped = false;
      useAssistant.setState({ busy: false });
    }
  }
}
