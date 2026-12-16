// Tabs and split view for one window.
//
// The focused tab is the window's one editable document (the store and the
// controller); other tabs are just files. Split view shows up to four tabs at
// once: the focused one in the editable pane, the rest in read-only panes that
// scroll on their own. Clicking a read-only pane makes it the focused tab.
import { create } from "zustand";
import { controller, openPath, save, setNextView } from "./actions";
import { recallView, rememberView } from "./viewMemory";
import { backend, type DocumentInfo } from "./backend";
import { isDirty, useStore } from "./store";
import { askUnsaved } from "./ui-bridge";
import { pickPdfs } from "./host";

export const MAX_SPLIT = 4;

export interface Tab {
  id: string;
  path: string;
  name: string;
  pinned: boolean;
}

interface TabsState {
  tabs: Tab[];
  activeId: string | null;
  /** Tab ids shown side by side, in screen order; empty or one id means no split. */
  split: string[];
  /** Recent-document thumbnails by path, for the pinned tabs' hover preview. */
  previews: Record<string, string>;
  /** This window's working session, from opening a document on the home screen until going back to it. */
  sessionId: string;
  /** The saved session this one continues, if any. */
  continuedFrom: string | null;
}

export const useTabs = create<TabsState>()(() => ({ tabs: [], activeId: null, split: [], previews: {}, sessionId: crypto.randomUUID(), continuedFrom: null }));

let nextId = 1;
const samePath = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();
const byId = (id: string | null) => useTabs.getState().tabs.find((t) => t.id === id) ?? null;

/** Pinned tabs always sit on the left, in their own order. */
function ordered(tabs: Tab[]): Tab[] {
  return [...tabs.filter((t) => t.pinned), ...tabs.filter((t) => !t.pinned)];
}

// The store's open, save-as and close are the only ways the window's document
// changes, so the tabs follow them here instead of in every caller.
function opened(doc: DocumentInfo): void {
  const s = useTabs.getState();
  const existing = s.tabs.find((t) => samePath(t.path, doc.path));
  if (existing) {
    useTabs.setState({ activeId: existing.id });
    return;
  }
  const tab: Tab = { id: `tab-${nextId++}`, path: doc.path, name: doc.name, pinned: false };
  const at = s.tabs.findIndex((t) => t.id === s.activeId);
  const tabs = [...s.tabs];
  tabs.splice(at < 0 ? tabs.length : at + 1, 0, tab);
  useTabs.setState({ tabs: ordered(tabs), activeId: tab.id });
  void loadPreviews();
}

function savedAs(doc: DocumentInfo): void {
  const { activeId, tabs } = useTabs.getState();
  useTabs.setState({ tabs: tabs.map((t) => (t.id === activeId ? { ...t, path: doc.path, name: doc.name } : t)) });
}

/** What "Continue" on the home screen brings back: the tabs, the split and the focused tab. */
interface Session {
  /** What the assistant's chats are saved under. */
  id?: string;
  tabs: { path: string; name: string; pinned: boolean }[];
  active: number;
  split: number[];
}

const SESSION_KEY = "tantou.lastSession";

export function lastSession(): Session | null {
  try {
    const s = JSON.parse(localStorage.getItem(SESSION_KEY) ?? "null") as Session | null;
    return s?.tabs?.length ? s : null;
  } catch {
    return null;
  }
}

/** Remembers the window's tabs and the focused tab's view just before the document closes. */
export function saveSession(): void {
  const { tabs, activeId, split, sessionId } = useTabs.getState();
  if (!tabs.length) return;
  const active = byId(activeId);
  if (active) rememberView(active.path, controller.captureView());
  const index = (id: string) => tabs.findIndex((t) => t.id === id);
  const session: Session = {
    id: sessionId,
    tabs: tabs.map(({ path, name, pinned }) => ({ path, name, pinned })),
    active: Math.max(0, activeId ? index(activeId) : 0),
    split: split.map(index).filter((i) => i >= 0),
  };
  localStorage.setItem(SESSION_KEY, JSON.stringify(session));
}

// Saved on every change too, so Continue also works after the app was closed.
useTabs.subscribe((s, prev) => {
  if (s.tabs !== prev.tabs || s.activeId !== prev.activeId || s.split !== prev.split) saveSession();
});

/** Going home closes the window's tabs and split (closing one tab never goes through here). */
function closedToHub(): void {
  useTabs.setState({ tabs: [], activeId: null, split: [], sessionId: crypto.randomUUID(), continuedFrom: null });
}

/** "Continue": reopens the last tabs and split as they were, or else the last file. */
export async function continueWork(fallbackPath: string | undefined): Promise<void> {
  const session = lastSession();
  if (!session) {
    if (fallbackPath) await openPath(fallbackPath);
    return;
  }
  const tabs: Tab[] = session.tabs.map((t) => ({ ...t, id: `tab-${nextId++}` }));
  const split = session.split.map((i) => tabs[i]?.id).filter((id): id is string => !!id);
  // A new id: another window may still be working in the session this one continues.
  useTabs.setState({ tabs, activeId: null, split: split.length > 1 ? split : [], sessionId: crypto.randomUUID(), continuedFrom: session.id ?? null });
  void loadPreviews();
  const active = tabs[session.active] ?? tabs[0];
  setNextView(recallView(active.path));
  await openPath(active.path);
  setNextView(undefined);
}

{
  const store = useStore.getState();
  const showViewer = store.showViewer;
  const setDoc = store.setDoc;
  const showHub = store.showHub;
  useStore.setState({
    showViewer: (doc) => {
      showViewer(doc);
      opened(doc);
    },
    setDoc: (doc) => {
      setDoc(doc);
      if (doc) savedAs(doc);
    },
    showHub: () => {
      saveSession();
      showHub();
      closedToHub();
    },
  });
}

/** The tab added last and when: files added together (several picked, an Explorer selection)
 *  line up after each other in the order they came, not each right after the current tab. */
let lastAdded: { id: string; at: number } | null = null;

/** Adds `path` as a tab next to the current one (or finds its tab); `focus` switches to it. */
export async function addTab(path: string, focus = false): Promise<void> {
  const s = useTabs.getState();
  let tab = s.tabs.find((t) => samePath(t.path, path));
  if (!tab) {
    tab = { id: `tab-${nextId++}`, path, name: path.split(/[\\/]/).pop() ?? path, pinned: false };
    const anchor = lastAdded && Date.now() - lastAdded.at < 5000 && s.tabs.some((t) => t.id === lastAdded?.id) ? lastAdded.id : s.activeId;
    lastAdded = { id: tab.id, at: Date.now() };
    const at = s.tabs.findIndex((t) => t.id === anchor);
    const tabs = [...s.tabs];
    tabs.splice(at < 0 ? tabs.length : at + 1, 0, tab);
    useTabs.setState({ tabs: ordered(tabs) });
    void loadPreviews();
  }
  if (focus) await focusTab(tab.id);
}

/** "+": picks a PDF and adds it as a tab next to the current one, without switching to it. */
export async function addTabFromDialog(): Promise<void> {
  for (const path of await pickPdfs()) await addTab(path);
}

/** Makes `id` the window's editable document (asks about unsaved changes first). */
export async function focusTab(id: string): Promise<void> {
  const { activeId } = useTabs.getState();
  const tab = byId(id);
  if (!tab || id === activeId) return;
  const current = byId(activeId);
  if (current) rememberView(current.path, controller.captureView());
  setNextView(recallView(tab.path));
  await openPath(tab.path, false, true);
  setNextView(undefined);
}

/** Focuses an open PDF by path; false when it isn't open or the user cancelled. */
export async function focusDocument(path: string): Promise<boolean> {
  const tab = useTabs.getState().tabs.find((t) => samePath(t.path, path));
  if (!tab) return false;
  await focusTab(tab.id);
  return useTabs.getState().activeId === tab.id && !!controller.document;
}

/** Closes a tab; the last one never closes (the window always shows a document). */
export async function closeTab(id: string): Promise<void> {
  const s = useTabs.getState();
  if (s.tabs.length < 2) return;
  if (id === s.activeId) {
    const st = useStore.getState();
    if (isDirty(st)) {
      const choice = await askUnsaved(st.doc?.name ?? "this document");
      if (choice === "cancel") return;
      if (choice === "save" && !(await save(false))) return;
    }
    const index = s.tabs.findIndex((t) => t.id === id);
    const inSplit = s.split.filter((t) => t !== id);
    const next = (inSplit.length ? byId(inSplit[0]) : null) ?? s.tabs[index + 1] ?? s.tabs[index - 1];
    await openPath(next.path, true);
    if (useTabs.getState().activeId !== next.id) return;
  }
  useTabs.setState((cur) => ({
    tabs: cur.tabs.filter((t) => t.id !== id),
    split: tidySplit(cur.split.filter((t) => t !== id)),
  }));
}

function tidySplit(split: string[]): string[] {
  return split.length < 2 ? [] : split;
}

export function togglePin(id: string): void {
  useTabs.setState((s) => ({ tabs: ordered(s.tabs.map((t) => (t.id === id ? { ...t, pinned: !t.pinned } : t))) }));
  void loadPreviews();
}

/** Moves tab `id` to where tab `target` is (drag and drop); pinned and unpinned stay apart. */
export function moveTab(id: string, target: string): void {
  useTabs.setState((s) => {
    const from = s.tabs.findIndex((t) => t.id === id);
    const to = s.tabs.findIndex((t) => t.id === target);
    if (from < 0 || to < 0 || from === to) return s;
    const tabs = [...s.tabs];
    const [tab] = tabs.splice(from, 1);
    tabs.splice(to, 0, { ...tab, pinned: tabs[Math.min(to, tabs.length - 1)]?.pinned ?? tab.pinned });
    return { tabs: ordered(tabs) };
  });
}

export function inSplit(id: string): boolean {
  return useTabs.getState().split.includes(id);
}

export function canSplit(): boolean {
  const { split } = useTabs.getState();
  return split.length === 0 || split.length < MAX_SPLIT;
}

/** Shows tab `id` next to what is on screen (up to four). */
export function addToSplit(id: string): void {
  useTabs.setState((s) => {
    const base = s.split.length ? s.split : s.activeId ? [s.activeId] : [];
    if (base.includes(id) || base.length >= MAX_SPLIT) return s;
    return { split: [...base, id] };
  });
}

/** Takes tab `id` out of the split; the focused tab moves to another pane first. */
export async function removeFromSplit(id: string): Promise<void> {
  const s = useTabs.getState();
  if (id === s.activeId) {
    const other = s.split.find((t) => t !== id);
    if (other) {
      await focusTab(other);
      if (useTabs.getState().activeId !== other) return;
    }
  }
  useTabs.setState((cur) => ({ split: tidySplit(cur.split.filter((t) => t !== id)) }));
}

/** Swaps two panes (drag a pane onto another). */
export function swapPanes(a: string, b: string): void {
  useTabs.setState((s) => {
    const i = s.split.indexOf(a);
    const j = s.split.indexOf(b);
    if (i < 0 || j < 0 || i === j) return s;
    const split = [...s.split];
    [split[i], split[j]] = [split[j], split[i]];
    return { split };
  });
}

/** Thumbnails come from the recent-documents list, which already keeps one per file. */
export async function loadPreviews(): Promise<void> {
  try {
    const recents = await backend.listRecent();
    const previews: Record<string, string> = {};
    for (const r of recents) if (r.thumbnail) previews[r.path.toLowerCase()] = r.thumbnail;
    useTabs.setState({ previews });
  } catch {
    // No preview is fine; the title still shows.
  }
}
