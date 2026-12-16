// Gateway to the Rust backend (one typed function per IPC command).
// Outside Tauri (plain browser, for UI checks) a small in-memory fake stands in.
import { Channel, invoke } from "@tauri-apps/api/core";
import type { GlassColors } from "./glass";

/** 1-based, inclusive page numbers. */
export interface PageRange {
  start: number;
  end: number;
}

export interface DocumentInfo {
  path: string;
  name: string;
  size: number;
}

export interface RecentDocument {
  path: string;
  name: string;
  folder: string;
  openedAt: number;
  pageCount?: number;
  thumbnail?: string;
}

export interface SystemInfo {
  accentPalette: string[] | null;
  glass: GlassColors;
  isDefaultPdfApp: boolean;
  version: string;
}

export interface BackendError {
  kind: string;
  message: string;
}

export type Matrix = [number, number, number, number, number, number];

export type EditOp =
  | { kind: "text"; pageIndex: number; matrix: Matrix; fontSize: number; lineHeight: number; color: [number, number, number]; lines: string[]; font?: FontFile }
  | { kind: "image"; pageIndex: number; matrix: Matrix; png: string }
  | { kind: "ink"; pageIndex: number; matrix: Matrix; color: [number, number, number]; width: number; strokes: number[][] }
  | { kind: "rotate"; pageIndex: number; degrees: number }
  | { kind: "deletePage"; pageIndex: number }
  /** Quads in user space, each: upper-left, upper-right, lower-left, lower-right corner. */
  | { kind: "highlight"; pageIndex: number; quads: number[][]; color: [number, number, number] }
  | { kind: "recolorAnnotation"; pageIndex: number; annotation: [number, number]; color: [number, number, number] }
  | { kind: "removeAnnotation"; pageIndex: number; annotation: [number, number] }
  | { kind: "replaceText"; pageIndex?: number; find: string; replace: string; font?: FontFile }
  | { kind: "restyleText"; pageIndex?: number; only?: string; font: FontFile }
  | { kind: "removeImage"; pageIndex: number; index: number }
  | { kind: "swapColor"; pageIndex?: number; from: [number, number, number]; to: [number, number, number]; tolerance?: number; target?: "all" | "fill" | "stroke" }
  | { kind: "pageBackground"; pageIndex?: number; color: [number, number, number] };

/** What a document is made of (rects in PDF points from the bottom-left corner). */
export interface Inventory {
  images: { pageIndex: number; index: number; rect: [number, number, number, number]; pixelWidth: number; pixelHeight: number }[];
  colors: { color: string; text: number; fill: number; stroke: number }[];
  fonts: { font: string; runs: number }[];
}

/** A font file on disk, one face of it. */
export interface FontFile {
  path: string;
  index: number;
  /** For a weight of a variable font, such as [["wght", 700]]. */
  variations?: [string, number][];
}

/** Just the file part of a font, as the engine takes it. */
export const fontFile = (f: FontFile): FontFile => ({ path: f.path, index: f.index, variations: f.variations ?? [] });

export interface FontInfo extends FontFile {
  family: string;
  style: string;
  bold: boolean;
  italic: boolean;
  source: "windows" | "downloaded";
}

/** Where added pages go. */
/** Where added pages go; `after` is a page number counted from 1. */
export type PagePosition = "start" | "end" | { after: number };

/** The AI service the assistant talks to (any OpenAI-compatible API). */
export interface AiSettings {
  baseUrl: string;
  model: string;
  /** The key itself never leaves the backend (it lives in Windows Credential Manager). */
  hasKey: boolean;
}

export interface AiModel {
  id: string;
  contextLength: number | null;
}

export interface AiToolCall {
  id: string;
  name: string;
  /** JSON text, exactly as the model wrote it. */
  arguments: string;
}

export interface AiMessage {
  role: "system" | "user" | "assistant" | "tool";
  content: string | null;
  toolCalls?: AiToolCall[];
  toolCallId?: string;
}

export interface AiToolDef {
  name: string;
  description: string;
  parameters: Record<string, unknown>;
}

export type AiEvent = { kind: "text"; delta: string } | { kind: "reasoning"; delta: string } | { kind: "toolCall"; name: string };

export interface AiReply {
  content: string;
  toolCalls: AiToolCall[];
  finishReason: string | null;
}

/** API: an OpenAI-compatible service and key. Subscription: the provider's own agent, signed in with an account. */
export type AiMode = "api" | "subscription";
export type AgentProvider = "claude" | "codex" | "gemini" | "grok";

export interface AgentStatus {
  mode: AiMode;
  provider: AgentProvider;
  /** The agents run on Node.js. */
  nodeFound: boolean;
  providers: { id: AgentProvider; name: string; installed: boolean; signedIn: boolean }[];
}

export type AgentEvent =
  | { kind: "text"; delta: string }
  | { kind: "activity"; text: string }
  | { kind: "toolCall"; callId: string; name: string; arguments: string }
  | { kind: "status"; text: string }
  | { kind: "url"; url: string };

export interface LoginMethod {
  id: string;
  name: string;
  description: string;
}

export type SignInOutcome = { kind: "signedIn" } | { kind: "choose"; methods: LoginMethod[] };

export interface Backend {
  /** Files queued for this window: the first opens, the rest become tabs. */
  takeLaunchFile(): Promise<string[]>;
  openDocument(path: string): Promise<DocumentInfo>;
  documentBytes(): Promise<Uint8Array>;
  replaceDocumentBytes(bytes: Uint8Array): Promise<void>;
  setDocumentPassword(password: string): Promise<void>;
  applyEdits(ops: EditOp[]): Promise<Uint8Array>;
  appendFiles(paths: string[], at: PagePosition): Promise<Uint8Array>;
  addBlankPage(at: PagePosition): Promise<Uint8Array>;
  /** Writes each part (1-based, inclusive pages) as its own file in `folder`; resolves to the paths. */
  splitDocument(parts: PageRange[], pageCount: number, folder: string): Promise<string[]>;
  saveDocument(path?: string): Promise<DocumentInfo>;
  closeDocument(): Promise<void>;
  listRecent(): Promise<RecentDocument[]>;
  updateRecent(path: string, pageCount?: number, thumbnail?: string): Promise<void>;
  removeRecent(path: string): Promise<void>;
  clearRecent(): Promise<void>;
  revealInFolder(path: string): Promise<void>;
  /** A PDF's bytes for a read-only split pane; the window's document is untouched. */
  readPdfFile(path: string): Promise<Uint8Array>;
  systemInfo(): Promise<SystemInfo>;
  openDefaultAppsSettings(): Promise<boolean>;
  aiGetSettings(): Promise<AiSettings>;
  /** `apiKey`: null keeps the stored key, "" removes it, anything else replaces it. */
  aiSaveSettings(settings: { baseUrl: string; model: string; apiKey: string | null }): Promise<AiSettings>;
  /** `apiKey` as for aiSaveSettings, but only for this request (testing before saving). */
  aiListModels(baseUrl: string, apiKey: string | null): Promise<AiModel[]>;
  aiChat(requestId: string, messages: AiMessage[], tools: AiToolDef[], onEvent: (event: AiEvent) => void): Promise<AiReply>;
  aiCancel(requestId: string): Promise<void>;
  agentGetStatus(): Promise<AgentStatus>;
  agentSaveSettings(mode: AiMode, provider: AgentProvider): Promise<AgentStatus>;
  /** Installs the agent if needed and signs in in the browser; with several ways to sign in and no `method`, returns them. */
  agentSignIn(provider: AgentProvider, method: string | null, onEvent: (event: AgentEvent) => void): Promise<SignInOutcome>;
  agentCancelSignIn(): Promise<void>;
  agentSignOut(provider: AgentProvider): Promise<AgentStatus>;
  /** `context` (instructions and document) is used when the conversation starts a new agent session. */
  agentPrompt(requestId: string, conversation: string, context: string, question: string, tools: AiToolDef[], onEvent: (event: AgentEvent) => void): Promise<string>;
  agentCancel(requestId: string): Promise<void>;
  agentToolResult(callId: string, ok: boolean, text: string): Promise<void>;
  agentEndConversation(conversation: string): Promise<void>;
  /** Installed and downloaded fonts whose family contains `query`. */
  fontsList(query?: string): Promise<FontInfo[]>;
  /** Downloads a Google Fonts family and returns its faces. */
  fontsDownload(family: string): Promise<FontInfo[]>;
  /** A face that shows all of `text`: from `family` when given, else a common one. */
  fontsPick(text: string, family?: string, bold?: boolean, italic?: boolean): Promise<FontInfo | null>;
  /** The bytes of a listed font file. */
  fontsBytes(path: string): Promise<Uint8Array>;
  /** The images, colours and fonts of a page, or of every page. */
  documentInventory(pageIndex?: number): Promise<Inventory>;
  /** An image file's bytes, from a path or an http(s) address. */
  imageFetch(source: string): Promise<Uint8Array>;
  /** A public web page or file: where redirects ended, its type and its bytes. */
  webFetch(url: string): Promise<{ url: string; contentType: string; bytes: Uint8Array }>;
}

export const isTauri = "__TAURI_INTERNALS__" in window;

const bytes = (buffer: ArrayBuffer) => new Uint8Array(buffer);

const tauriBackend: Backend = {
  takeLaunchFile: () => invoke("take_launch_file"),
  openDocument: (path) => invoke("open_document", { path }),
  documentBytes: async () => bytes(await invoke<ArrayBuffer>("document_bytes")),
  replaceDocumentBytes: (data) => invoke("replace_document_bytes", data),
  setDocumentPassword: (password) => invoke("set_document_password", { password }),
  applyEdits: async (ops) => bytes(await invoke<ArrayBuffer>("apply_edits", { ops })),
  appendFiles: async (paths, at) => bytes(await invoke<ArrayBuffer>("append_files", { paths, at })),
  addBlankPage: async (at) => bytes(await invoke<ArrayBuffer>("add_blank_page", { at })),
  splitDocument: (parts, pageCount, folder) => invoke<string[]>("split_document", { parts, pageCount, folder }),
  saveDocument: (path) => invoke("save_document", { path: path ?? null }),
  closeDocument: () => invoke("close_document"),
  listRecent: () => invoke("list_recent"),
  updateRecent: (path, pageCount, thumbnail) => invoke("update_recent", { path, pageCount: pageCount ?? null, thumbnail: thumbnail ?? null }),
  removeRecent: (path) => invoke("remove_recent", { path }),
  clearRecent: () => invoke("clear_recent"),
  revealInFolder: (path) => invoke("reveal_in_folder", { path }),
  readPdfFile: async (path) => bytes(await invoke<ArrayBuffer>("read_pdf_file", { path })),
  systemInfo: () => invoke("system_info"),
  openDefaultAppsSettings: () => invoke("open_default_apps_settings"),
  aiGetSettings: () => invoke("ai_get_settings"),
  aiSaveSettings: ({ baseUrl, model, apiKey }) => invoke("ai_save_settings", { baseUrl, model, apiKey }),
  aiListModels: (baseUrl, apiKey) => invoke("ai_list_models", { baseUrl, apiKey }),
  aiChat: (requestId, messages, tools, onEvent) => {
    const channel = new Channel<AiEvent>();
    channel.onmessage = onEvent;
    return invoke("ai_chat", { requestId, messages, tools, onEvent: channel });
  },
  aiCancel: (requestId) => invoke("ai_cancel", { requestId }),
  agentGetStatus: () => invoke("agent_get_status"),
  agentSaveSettings: (mode, provider) => invoke("agent_save_settings", { mode, provider }),
  agentSignIn: (provider, method, onEvent) => {
    const channel = new Channel<AgentEvent>();
    channel.onmessage = onEvent;
    return invoke("agent_sign_in", { provider, method, onEvent: channel });
  },
  agentCancelSignIn: () => invoke("agent_cancel_sign_in"),
  agentSignOut: (provider) => invoke("agent_sign_out", { provider }),
  agentPrompt: (requestId, conversation, context, question, tools, onEvent) => {
    const channel = new Channel<AgentEvent>();
    channel.onmessage = onEvent;
    return invoke("agent_prompt", { requestId, conversation, context, question, tools, onEvent: channel });
  },
  agentCancel: (requestId) => invoke("agent_cancel", { requestId }),
  agentToolResult: (callId, ok, text) => invoke("agent_tool_result", { callId, ok, text }),
  agentEndConversation: (conversation) => invoke("agent_end_conversation", { conversation }),
  fontsList: (query) => invoke("fonts_list", { query: query ?? null }),
  fontsDownload: (family) => invoke("fonts_download", { family }),
  fontsPick: (text, family, bold, italic) => invoke("fonts_pick", { text, family: family ?? null, bold: bold ?? null, italic: italic ?? null }),
  fontsBytes: async (path) => bytes(await invoke<ArrayBuffer>("fonts_bytes", { path })),
  documentInventory: (pageIndex) => invoke("document_inventory", { pageIndex: pageIndex ?? null }),
  imageFetch: async (source) => bytes(await invoke<ArrayBuffer>("image_fetch", { source })),
  webFetch: async (url) => {
    // One line of JSON, then the body.
    const reply = bytes(await invoke<ArrayBuffer>("web_fetch", { url }));
    const end = reply.indexOf(10);
    const head = JSON.parse(new TextDecoder().decode(reply.subarray(0, end))) as { url: string; contentType: string };
    return { ...head, bytes: reply.slice(end + 1) };
  },
};

/** Browser stand-in: serves /qa/sample.pdf and keeps recents in memory. Edits are no-ops. */
function createFakeBackend(): Backend {
  let current: { info: DocumentInfo; data: Uint8Array } | null = null;
  let recents: RecentDocument[] = [];
  const load = async (path: string) => {
    const response = await fetch(path.startsWith("/") ? path : "/qa/sample.pdf");
    if (!response.ok) throw { kind: "notFound", message: `Couldn't find "${path}".` } satisfies BackendError;
    return new Uint8Array(await response.arrayBuffer());
  };
  return {
    takeLaunchFile: async () => new URLSearchParams(location.search).getAll("open"),
    openDocument: async (path) => {
      const data = await load(path);
      const name = path.split(/[\\/]/).pop() ?? path;
      current = { info: { path, name, size: data.length }, data };
      recents = [{ path, name, folder: "Browser preview", openedAt: Date.now() }, ...recents.filter((r) => r.path !== path)];
      return current.info;
    },
    documentBytes: async () => current?.data.slice() ?? new Uint8Array(),
    replaceDocumentBytes: async (data) => {
      if (current) current.data = data.slice();
    },
    setDocumentPassword: async () => undefined,
    applyEdits: async () => current?.data.slice() ?? new Uint8Array(),
    appendFiles: async () => current?.data.slice() ?? new Uint8Array(),
    addBlankPage: async () => current?.data.slice() ?? new Uint8Array(),
    splitDocument: async (parts, _pageCount, folder) => parts.map((_, i) => `${folder}/sample - part ${i + 1}.pdf`),
    saveDocument: async (path) => ({ ...(current?.info ?? { path: "", name: "", size: 0 }), ...(path ? { path, name: path.split(/[\\/]/).pop() ?? path } : {}) }),
    closeDocument: async () => {
      current = null;
    },
    listRecent: async () => recents,
    updateRecent: async (path, pageCount, thumbnail) => {
      recents = recents.map((r) => (r.path === path ? { ...r, pageCount: pageCount ?? r.pageCount, thumbnail: thumbnail ?? r.thumbnail } : r));
    },
    removeRecent: async (path) => {
      recents = recents.filter((r) => r.path !== path);
    },
    clearRecent: async () => {
      recents = [];
    },
    revealInFolder: async () => {},
    readPdfFile: async (path) => load(path),
    systemInfo: async () => ({
      accentPalette: null,
      glass: { shade: "rgb(0 0 0 / 75%)", tint: null },
      isDefaultPdfApp: false,
      version: "dev",
    }),
    openDefaultAppsSettings: async () => false,
    ...createFakeAi(),
    ...createFakeAgents(),
    fontsList: async () => [],
    fontsPick: async () => null,
    fontsBytes: async () => new Uint8Array(),
    documentInventory: async () => ({ images: [], colors: [], fonts: [] }),
    imageFetch: async () => {
      throw { kind: "ai", message: "Images can be added in the app, not in the browser preview." } satisfies BackendError;
    },
    webFetch: async () => {
      throw { kind: "ai", message: "Web pages can be read in the app, not in the browser preview." } satisfies BackendError;
    },
    fontsDownload: async () => {
      throw { kind: "ai", message: "Fonts work in the app, not in the browser preview." } satisfies BackendError;
    },
  };
}

/**
 * Browser stand-in for the AI service: answers in a few streamed chunks, and
 * asks for one add_text call when a message says "stamp", so the assistant's
 * tool loop can be exercised without a server.
 */
/** Browser stand-in for the subscription agents: API mode only. */
function createFakeAgents(): Pick<Backend, "agentGetStatus" | "agentSaveSettings" | "agentSignIn" | "agentCancelSignIn" | "agentSignOut" | "agentPrompt" | "agentCancel" | "agentToolResult" | "agentEndConversation"> {
  let status: AgentStatus = {
    mode: "api",
    provider: "claude",
    nodeFound: true,
    providers: (["claude", "codex", "gemini", "grok"] as const).map((id) => ({ id, name: { claude: "Claude", codex: "ChatGPT", gemini: "Gemini", grok: "Grok" }[id], installed: false, signedIn: false })),
  };
  const unavailable = async (): Promise<never> => {
    throw { kind: "ai", message: "Subscriptions work in the app, not in the browser preview." } satisfies BackendError;
  };
  return {
    agentGetStatus: async () => status,
    agentSaveSettings: async (mode, provider) => (status = { ...status, mode, provider }),
    agentSignIn: unavailable,
    agentCancelSignIn: async () => {},
    agentSignOut: async () => status,
    agentPrompt: unavailable,
    agentCancel: async () => {},
    agentToolResult: async () => {},
    agentEndConversation: async () => {},
  };
}

function createFakeAi(): Pick<Backend, "aiGetSettings" | "aiSaveSettings" | "aiListModels" | "aiChat" | "aiCancel"> {
  let settings: AiSettings = { baseUrl: "http://localhost:11434", model: "fake-model", hasKey: false };
  const cancelled = new Set<string>();
  const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
  return {
    aiGetSettings: async () => settings,
    aiSaveSettings: async ({ baseUrl, model, apiKey }) => {
      settings = { baseUrl, model, hasKey: apiKey === null ? settings.hasKey : apiKey !== "" };
      return settings;
    },
    aiListModels: async (baseUrl) => {
      await wait(300);
      if (!baseUrl.startsWith("http")) throw { kind: "ai", message: "Couldn't reach the AI service. Check the address." } satisfies BackendError;
      return [
        { id: "fake-model", contextLength: 32768 },
        { id: "fake-model-large", contextLength: 65536 },
      ];
    },
    aiChat: async (requestId, messages, _tools, onEvent) => {
      const last = messages.at(-1);
      if (last?.role === "user" && /stamp/i.test(last.content ?? "")) {
        onEvent({ kind: "toolCall", name: "add_text" });
        return { content: "", toolCalls: [{ id: "call_0", name: "add_text", arguments: '{"page":1,"x":72,"y":72,"text":"APPROVED","fontSize":18,"color":"#c42b1c"}' }], finishReason: "tool_calls" };
      }
      const table = "<think>The user wants a table.</think>Here are the amounts (página 1, 2ページ):\n\n| Line | Item | Amount |\n|---|---|---:|\n| 1 | Invoice total | **12,345 yen** |\n| 2 | Same again, see page 2 | 12,345 yen |\n\nThat's all.";
      const answer =
        last?.role === "tool"
          ? "Done: I added **APPROVED** at the top of page 1."
          : /table/i.test(last?.content ?? "")
            ? table
            : "This is a *fake* answer from the browser preview.\n\n- It streams in pieces\n- It mentions page 2 so links can be checked";
      for (const word of answer.split(/(?<= )/)) {
        if (cancelled.delete(requestId)) throw { kind: "ai", message: "Stopped." } satisfies BackendError;
        onEvent({ kind: "text", delta: word });
        await wait(40);
      }
      return { content: answer, toolCalls: [], finishReason: "stop" };
    },
    aiCancel: async (requestId) => void cancelled.add(requestId),
  };
}

export const backend: Backend = isTauri ? tauriBackend : createFakeBackend();

/** Human-readable message for anything a backend call or pdf.js throws. */
export function errorMessage(error: unknown): string {
  if (typeof error === "string") return error;
  if (error && typeof error === "object" && "message" in error && typeof error.message === "string") return error.message;
  return "Something went wrong.";
}
