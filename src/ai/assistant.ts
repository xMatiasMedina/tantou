// The assistant: chats about the PDFs open in this window. Each turn sends the
// question with the focused document's text (rebuilt every turn, so page changes
// are seen) and the names of the other open PDFs, streams the answer, and runs any
// tools the model asks for until it answers in words. Chats belong to the window's
// session, not to one PDF: switching tabs keeps them, and they are saved so that
// "Continue" brings them back. The Rust side does the HTTP; the key never reaches here.
import { create } from "zustand";
import { controller } from "../actions";
import { backend, errorMessage, type AgentEvent, type AgentStatus, type AiMessage, type AiModel, type AiSettings } from "../backend";
import { useStore } from "../store";
import { saveSession, useTabs } from "../tabs";
import { loadChats, saveChats, type SavedChat } from "./chatStore";
import { documentPages, forgetOtherDocuments } from "./documentText";
import { formFieldCount } from "./formFields";
import { labelOf, openDocuments, samePath } from "./openDocuments";
import { buildSystemPrompt, CHARS_PER_TOKEN, DEFAULT_CONTEXT, DOCUMENT_SHARE } from "./prompt";
import { runTool, TOOL_DEFS, toolsFor } from "./tools";

/** Text selected in a document that a question is about. */
export interface Quote {
  text: string;
  /** Page it starts on, from 1; null when unknown. */
  page: number | null;
  /** The document it was selected in. */
  path: string | null;
}

export interface ChatEntry {
  id: string;
  kind: "user" | "assistant" | "activity" | "error";
  text: string;
  /** The PDF in focus when this was written: what its page numbers refer to. */
  path?: string;
  /** The selected text a user's question is about. */
  quote?: Quote;
  /** Assistant entry still waiting for its first words. */
  thinking?: boolean;
  failed?: boolean;
}

export interface Chat {
  id: string;
  title: string;
  /** The user named it: the first question no longer does. */
  renamed: boolean;
  updated: number;
  entries: ChatEntry[];
  busy: boolean;
  /** Text typed and not sent yet. */
  draft: string;
  /** Selected text attached to the next question ("Ask AI" in the right-click menu). */
  quote: Quote | null;
}

interface AssistantState {
  open: boolean;
  settings: AiSettings | null;
  /** API or subscription, and where each subscription provider stands. */
  agent: AgentStatus | null;
  /** Context length of the configured model, when the service says. */
  contextLength: number | null;
  /** This session's chats; there is always at least one. */
  chats: Chat[];
  activeId: string;
}

/** One answer in progress. */
interface Run {
  requestId: string | null;
  /** A subscription agent's request (stopped with `agentCancel`). */
  isAgent: boolean;
  stopped: boolean;
  /** The PDF this answer works on; the user may focus another one meanwhile. */
  target: { path: string };
}

/** What a chat keeps besides what is on screen. */
interface Talk {
  /** The conversation as sent to the model (no system message: that is rebuilt each turn). */
  history: AiMessage[];
  /** The subscription agent's session for this chat. */
  conversation: string;
  run: Run | null;
}

function emptyChat(): Chat {
  return { id: crypto.randomUUID(), title: "New chat", renamed: false, updated: Date.now(), entries: [], busy: false, draft: "", quote: null };
}

const newTalk = (history: AiMessage[] = []): Talk => ({ history, conversation: crypto.randomUUID(), run: null });

const first = emptyChat();
const talks = new Map<string, Talk>([[first.id, newTalk()]]);

export const useAssistant = create<AssistantState>()(() => ({
  open: false,
  settings: null,
  agent: null,
  contextLength: null,
  chats: [first],
  activeId: first.id,
}));

/** The chat on screen. */
export const activeChat = (s: AssistantState): Chat => s.chats.find((c) => c.id === s.activeId) ?? s.chats[0];

/** Subscription agents have large windows (200k tokens and more). */
const AGENT_CONTEXT = 200_000;
/** Rounds of tool calls in one answer; working across several PDFs takes more than one PDF does. */
const MAX_ROUNDS = 24;

let counter = 0;
const entryId = () => `entry-${Date.now().toString(36)}-${(counter++).toString(36)}`;

function patchChat(id: string, change: Partial<Chat> | ((chat: Chat) => Partial<Chat>)): void {
  useAssistant.setState((s) => ({
    chats: s.chats.map((c) => (c.id === id ? { ...c, ...(typeof change === "function" ? change(c) : change) } : c)),
  }));
}

/** Writes entries into one chat, whichever is on screen. */
function writer(chatId: string) {
  const entries = (change: (list: ChatEntry[]) => ChatEntry[]) => patchChat(chatId, (c) => ({ entries: change(c.entries) }));
  return {
    push(entry: Omit<ChatEntry, "id">): string {
      const id = entryId();
      entries((list) => [...list, { id, ...entry }]);
      return id;
    },
    patch(id: string, change: Partial<ChatEntry> | ((entry: ChatEntry) => Partial<ChatEntry>)): void {
      entries((list) => list.map((e) => (e.id === id ? { ...e, ...(typeof change === "function" ? change(e) : change) } : e)));
    },
    drop: (id: string) => entries((list) => list.filter((e) => e.id !== id)),
    /** Drops answer bubbles that never got past thinking; keeps any words they got. */
    dropEmptyAnswers: () => entries((list) => list.filter((e) => e.kind !== "assistant" || visibleText(e.text))),
    get: (id: string) => useAssistant.getState().chats.find((c) => c.id === chatId)?.entries.find((e) => e.id === id),
  };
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
  const status = backend
    .agentGetStatus()
    .then((agent) => useAssistant.setState({ agent }))
    .catch(() => useAssistant.setState({ agent: null }));
  try {
    const settings = await backend.aiGetSettings();
    useAssistant.setState({ settings });
    await status;
    if (usesAgent()) return;
    // The context length only sizes how much text is sent; without it a safe default is used.
    const models: AiModel[] = settings.baseUrl ? await backend.aiListModels(settings.baseUrl, null).catch(() => []) : [];
    useAssistant.setState({ contextLength: models.find((m) => m.id === settings.model)?.contextLength ?? null });
  } catch {
    useAssistant.setState({ settings: null, contextLength: null });
  }
}

export function toggleAssistant(open = !useAssistant.getState().open): void {
  useAssistant.setState({ open });
  if (open && (!useAssistant.getState().settings || !useAssistant.getState().agent)) void refreshAiSettings();
}

/** Longest selection sent with a question; the model can read the rest in the document. */
const MAX_QUOTE = 12_000;

/** Opens the assistant with the selected text attached to the next question. */
export function askAbout(text: string, page: number | null): void {
  const clean = text.trim();
  if (!clean) return;
  toggleAssistant(true);
  const path = useStore.getState().doc?.path ?? null;
  patchChat(useAssistant.getState().activeId, { quote: { text: clean.slice(0, MAX_QUOTE), page, path } });
}

export const dropQuote = () => patchChat(useAssistant.getState().activeId, { quote: null });
export const setDraft = (draft: string) => patchChat(useAssistant.getState().activeId, { draft });

/** The question as the model gets it: where the user is, and the text it is about. */
function fullQuestion(question: string, quote: Quote | null): string {
  const s = useStore.getState();
  const parts: string[] = [];
  if (s.doc) {
    const others = openDocuments().filter((d) => !d.focused);
    const also = others.length ? ` Also open: ${others.map((d) => `"${d.label}"`).join(", ")}.` : "";
    parts.push(`[In focus: "${labelOf(s.doc.path)}", page ${s.currentPage}.${also}]`);
  }
  if (quote) {
    const where = `${quote.page ? ` on page ${quote.page}` : ""}${quote.path ? ` of "${labelOf(quote.path)}"` : ""}`;
    parts.push(`I selected this text${where}:`, `<selection>\n${quote.text}\n</selection>`);
  }
  return [...parts, question].join("\n\n");
}

// ---------- Managing chats ----------

const unused = (c: Chat) => !c.entries.length && !c.draft.trim() && !c.quote && !c.renamed;

/** Shows a chat; an unused one left behind goes away. */
export function selectChat(id: string): void {
  const s = useAssistant.getState();
  if (id === s.activeId || !s.chats.some((c) => c.id === id)) return;
  const left = activeChat(s);
  if (unused(left)) talks.delete(left.id);
  useAssistant.setState({ activeId: id, chats: unused(left) ? s.chats.filter((c) => c !== left) : s.chats });
  saveSoon();
}

/** Starts another chat; the others stay, and keep answering if they were. */
export function newChat(): void {
  const s = useAssistant.getState();
  if (unused(activeChat(s))) return;
  const chat = emptyChat();
  talks.set(chat.id, newTalk());
  useAssistant.setState({ chats: [...s.chats, chat], activeId: chat.id });
}

export function renameChat(id: string, title: string): void {
  const name = title.trim().slice(0, 80);
  if (name) patchChat(id, { title: name, renamed: true });
}

export function deleteChat(id: string): void {
  endTalk(id);
  const s = useAssistant.getState();
  const rest = s.chats.filter((c) => c.id !== id);
  if (!rest.length) {
    const chat = emptyChat();
    talks.set(chat.id, newTalk());
    useAssistant.setState({ chats: [chat], activeId: chat.id });
    return;
  }
  const newest = rest.reduce((a, b) => (b.updated > a.updated ? b : a));
  useAssistant.setState({ chats: rest, activeId: s.activeId === id ? newest.id : s.activeId });
}

function endTalk(id: string): void {
  const talk = talks.get(id);
  if (!talk) return;
  void stopRun(talk.run);
  talks.delete(id);
  void backend.agentEndConversation(talk.conversation).catch(() => undefined);
}

async function stopRun(run: Run | null): Promise<void> {
  if (!run) return;
  run.stopped = true;
  if (run.requestId) await (run.isAgent ? backend.agentCancel(run.requestId) : backend.aiCancel(run.requestId)).catch(() => undefined);
}

/** Stops the answer of the chat on screen. */
export function stop(): void {
  void stopRun(talks.get(useAssistant.getState().activeId)?.run ?? null);
}

/** Before the window closes: stops running answers, waits until the backend has the stop, and saves. */
export async function stopBeforeClose(): Promise<void> {
  await Promise.all([...talks.values()].map((t) => stopRun(t.run)));
  await saveNow();
}

// ---------- Saving and restoring ----------

/** The session the chats in memory belong to. */
let session = useTabs.getState().sessionId;
let saveTimer = 0;
/** A saved session is being read: nothing may be written over it yet. */
let restoring = false;

function saveSoon(): void {
  if (!saveTimer) saveTimer = window.setTimeout(() => void saveNow(), 800);
}

async function saveNow(): Promise<void> {
  window.clearTimeout(saveTimer);
  saveTimer = 0;
  if (restoring) return;
  const s = useAssistant.getState();
  const chats: SavedChat[] = s.chats
    .filter((c) => c.entries.length)
    .map((c) => ({
      id: c.id,
      title: c.title,
      renamed: c.renamed,
      updated: c.updated,
      entries: c.entries.filter((e) => e.kind !== "assistant" || visibleText(e.text)),
      history: talks.get(c.id)?.history ?? [],
    }));
  // The window last worked in is the one "Continue" brings back.
  saveSession();
  try {
    await saveChats({ session, updated: Date.now(), open: s.open, activeId: s.activeId, chats });
  } catch (error) {
    console.error("The chats couldn't be saved", error);
  }
}

/** Ends this session's chats (they stay saved) and shows those saved under `from`, if any. */
async function switchSession(id: string, from: string | null): Promise<void> {
  void saveNow();
  restoring = false;
  for (const chatId of [...talks.keys()]) endTalk(chatId);
  session = id;
  const chat = emptyChat();
  talks.set(chat.id, newTalk());
  useAssistant.setState({ chats: [chat], activeId: chat.id });
  if (!from) return;
  restoring = true;
  const saved = await loadChats(from).catch(() => null);
  if (session !== id) return;
  restoring = false;
  if (!saved?.chats.length) return;
  for (const c of saved.chats) {
    answerUnansweredCalls(c.history);
    talks.set(c.id, newTalk(c.history));
  }
  const chats = saved.chats.map(({ history: _, ...c }): Chat => ({ ...c, busy: false, draft: "", quote: null }));
  useAssistant.setState((s) => {
    // Anything already typed while the chats were loading stays, as a new chat on screen.
    const typed = s.chats.filter((c) => !unused(c));
    const activeId = typed[0]?.id ?? (chats.some((c) => c.id === saved.activeId) ? saved.activeId : chats[chats.length - 1].id);
    return { chats: [...chats, ...typed], activeId };
  });
  if (saved.open) toggleAssistant(true);
}

useTabs.subscribe((s, prev) => {
  if (s.sessionId !== prev.sessionId) void switchSession(s.sessionId, s.continuedFrom);
});

useAssistant.subscribe((s, prev) => {
  if (s.open !== prev.open || s.chats !== prev.chats) saveSoon();
});

// Saved under another name: what the chats say about that document now points at the new
// file. (Only Save changes `doc` without resetting the edits.)
useStore.subscribe((s, prev) => {
  if (!s.doc || !prev.doc || s.doc === prev.doc || s.items !== prev.items || samePath(s.doc.path, prev.doc.path)) return;
  const [from, to] = [prev.doc.path, s.doc.path];
  for (const talk of talks.values()) if (talk.run && samePath(talk.run.target.path, from)) talk.run.target.path = to;
  const entry = (e: ChatEntry): ChatEntry => ({
    ...e,
    ...(samePath(e.path, from) ? { path: to } : {}),
    ...(e.quote && samePath(e.quote.path, from) ? { quote: { ...e.quote, path: to } } : {}),
  });
  useAssistant.setState((a) => ({ chats: a.chats.map((c) => ({ ...c, entries: c.entries.map(entry) })) }));
});

// ---------- Asking ----------

async function systemPrompt(contextLength = useAssistant.getState().contextLength): Promise<string> {
  const s = useStore.getState();
  return buildSystemPrompt({
    name: s.doc ? labelOf(s.doc.path) : "the document",
    others: openDocuments()
      .filter((d) => !d.focused)
      .map((d) => d.label),
    currentPage: s.currentPage,
    pages: await documentPages(),
    contextLength,
    today: new Date(),
    formFields: await formFieldCount(),
  });
}

/** Keeps the conversation inside the model's window by dropping the oldest whole turns. */
function trimHistory(history: AiMessage[]): void {
  const limit = (useAssistant.getState().contextLength ?? DEFAULT_CONTEXT) * (1 - DOCUMENT_SHARE) * CHARS_PER_TOKEN * 0.8;
  const size = () => history.reduce((n, m) => n + (m.content?.length ?? 0) + (m.toolCalls?.reduce((k, c) => k + c.arguments.length, 0) ?? 0), 0);
  while (size() > limit) {
    const nextTurn = history.findIndex((m, i) => i > 0 && m.role === "user");
    if (nextTurn <= 0) break;
    history.splice(0, nextTurn);
  }
}

/**
 * A turn that broke off between a tool request and its results would leave
 * calls without answers, which services reject on the next request: answer
 * each with "not run".
 */
function answerUnansweredCalls(history: AiMessage[]): void {
  const index = history.findLastIndex((m) => m.role === "assistant" && m.toolCalls?.length);
  if (index < 0) return;
  const answered = new Set(history.slice(index + 1).map((m) => m.toolCallId));
  for (const call of history[index].toolCalls ?? []) {
    if (!answered.has(call.id)) history.push({ role: "tool", toolCallId: call.id, content: JSON.stringify({ ok: false, error: "Not run: the user stopped the reply." }) });
  }
}

/** A chat's name, from its first question. */
function titleFrom(question: string): string {
  const line = question.replace(/\s+/g, " ").trim();
  return line.length > 60 ? `${line.slice(0, 60).trimEnd()}…` : line;
}

/** Asks in the chat on screen. */
export async function ask(question: string): Promise<void> {
  const text = question.trim();
  const chat = activeChat(useAssistant.getState());
  const talk = talks.get(chat.id);
  const path = useStore.getState().doc?.path;
  if (!text || chat.busy || !talk || !path || !controller.document) return;
  const content = fullQuestion(text, chat.quote);
  const run: Run = { requestId: null, isAgent: false, stopped: false, target: { path } };
  talk.run = run;
  patchChat(chat.id, {
    busy: true,
    draft: "",
    quote: null,
    updated: Date.now(),
    ...(chat.entries.length || chat.renamed ? {} : { title: titleFrom(text) }),
  });
  writer(chat.id).push({ kind: "user", text, path, quote: chat.quote ?? undefined });
  forgetOtherDocuments();
  if (!useAssistant.getState().settings || !useAssistant.getState().agent) await refreshAiSettings();
  if (usesAgent()) await askAgent(chat.id, talk, run, content);
  else await askApi(chat.id, talk, run, content);
}

/** The answer ended: the chat can take the next question. */
function finish(chatId: string, talk: Talk): void {
  talk.run = null;
  patchChat(chatId, { busy: false, updated: Date.now() });
}

async function askApi(chatId: string, talk: Talk, run: Run, question: string): Promise<void> {
  const { push, patch, drop, dropEmptyAnswers } = writer(chatId);
  const { history } = talk;
  /** False once the chat was deleted or its session closed: a late answer must not go anywhere. */
  const current = () => talks.get(chatId) === talk;
  history.push({ role: "user", content: question });
  trimHistory(history);
  try {
    for (let round = 0; round < MAX_ROUNDS; round++) {
      const answerId = push({ kind: "assistant", text: "", thinking: true, path: run.target.path });
      const system = await systemPrompt();
      if (run.stopped) throw new Error("Stopped.");
      const requestId = crypto.randomUUID();
      run.requestId = requestId;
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
      const reply = await backend.aiChat(requestId, [{ role: "system", content: system }, ...history], TOOL_DEFS, (event) => {
        if (done || event.kind !== "text") return;
        pending += event.delta;
        if (!frame) frame = requestAnimationFrame(flush);
      });
      done = true;
      cancelAnimationFrame(frame);
      if (!current()) return;
      run.requestId = null;
      // Reasoning stays out of the history: models are trained without their old thoughts.
      const content = visibleText(reply.content);
      history.push({ role: "assistant", content: content || null, toolCalls: reply.toolCalls.length ? reply.toolCalls : undefined });
      if (content) patch(answerId, { text: content, thinking: false });
      else drop(answerId);
      if (!reply.toolCalls.length) {
        if (!content) push({ kind: "error", text: "The AI service sent an empty answer." });
        return;
      }
      for (const call of reply.toolCalls) {
        if (run.stopped) throw new Error("Stopped.");
        const outcome = await runTool(call, run);
        if (!current()) return;
        push({ kind: "activity", text: outcome.summary, failed: outcome.failed });
        history.push({ role: "tool", toolCallId: call.id, content: JSON.stringify(outcome.data) });
      }
    }
    push({ kind: "error", text: "Stopped after several steps without a final answer. Ask again to continue." });
  } catch (error) {
    if (!current()) return;
    dropEmptyAnswers();
    if (run.stopped) push({ kind: "activity", text: "Stopped" });
    else push({ kind: "error", text: errorMessage(error) });
    answerUnansweredCalls(history);
  } finally {
    if (current()) finish(chatId, talk);
  }
}

/**
 * The instructions and document for a new agent session. A session that
 * starts mid-conversation (the agent stopped while idle, or the chat was
 * restored) also gets what was said so far, so the conversation carries on.
 */
async function agentContext(history: AiMessage[]): Promise<string> {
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
async function askAgent(chatId: string, talk: Talk, run: Run, question: string): Promise<void> {
  const { push, patch, drop, dropEmptyAnswers, get } = writer(chatId);
  const { history } = talk;
  const current = () => talks.get(chatId) === talk;
  run.isAgent = true;
  // Words go into the newest answer bubble; tool activity closes it, and the
  // words after it start a new one, so the log reads in order.
  const bubble = () => push({ kind: "assistant", text: "", thinking: true, path: run.target.path });
  let answerId = bubble();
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
    const entry = get(answerId);
    if (entry && !visibleText(entry.text)) drop(answerId);
  };
  const note = (entry: Omit<ChatEntry, "id">) => {
    if (done || !current()) return;
    closeBubble();
    push(entry);
    answerId = bubble();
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
        void runTool({ id: event.callId, name: event.name, arguments: event.arguments }, run).then((outcome) => {
          note({ kind: "activity", text: outcome.summary, failed: outcome.failed });
          void backend.agentToolResult(event.callId, !outcome.failed, JSON.stringify(outcome.data));
        });
        break;
      case "url":
        break;
    }
  };
  try {
    const context = await agentContext(history);
    history.push({ role: "user", content: question });
    if (run.stopped) throw new Error("Stopped.");
    run.requestId = crypto.randomUUID();
    const answer = await backend.agentPrompt(run.requestId, talk.conversation, context, question, toolsFor(useAssistant.getState().agent?.provider), onEvent);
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
    dropEmptyAnswers();
    if (run.stopped) push({ kind: "activity", text: "Stopped" });
    else push({ kind: "error", text: errorMessage(error) });
    // A failed sign-in shows in Settings and in the panel.
    void refreshAiSettings();
  } finally {
    if (current()) finish(chatId, talk);
  }
}
