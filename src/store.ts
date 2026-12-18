import type { FontInfo } from "./backend";
// Window state (Zustand). Overlay items are the not-yet-saved text boxes,
// signatures and drawings; their geometry is in PDF points on the page's own (unrotated
// by the view) coordinate space, so zoom and view rotation never move them.
import { create } from "zustand";
import type { DocumentInfo } from "./backend";
import { INK_COLORS, PEN_WIDTHS } from "./palette";

export interface TextItem {
  id: string;
  kind: "text";
  page: number; // 0-based
  x: number;
  y: number;
  text: string;
  fontSize: number;
  color: string;
  /** A font chosen for this text; the built-in one when absent. */
  font?: FontInfo;
}

export interface ImageItem {
  id: string;
  kind: "image";
  page: number;
  x: number;
  y: number;
  w: number;
  h: number;
  src: string; // PNG data URL
}

/** One freehand stroke. */
export interface InkItem {
  id: string;
  kind: "ink";
  page: number;
  /** Box around the stroke; moving the item moves the box. */
  x: number;
  y: number;
  w: number;
  h: number;
  /** Flat x, y pairs relative to the box's top-left corner. */
  points: number[];
  color: string;
  /** Line width in points. */
  width: number;
}

/** Marked text: one rectangle per marked line, saved as a PDF highlight annotation. */
export interface HighlightItem {
  id: string;
  kind: "highlight";
  page: number;
  /** Box around every rectangle. */
  x: number;
  y: number;
  w: number;
  h: number;
  /** Flat x, y, w, h quadruples in base space (not relative to the box). */
  rects: number[];
  color: string;
}

/** A drawn shape; its strokes come from `shapeStrokes` (pdf/shapes.ts). */
export interface ShapeItem {
  id: string;
  kind: "shape";
  shape: "rect" | "ellipse" | "line" | "arrow";
  page: number;
  /** Box in base space; a line runs corner to corner across it. */
  x: number;
  y: number;
  w: number;
  h: number;
  /** A line or arrow that runs from the bottom-left corner up to the top-right one. */
  rising?: boolean;
  /** An arrow that points at its left end instead of its right one. */
  flip?: boolean;
  color: string;
  /** Line width in points. */
  width: number;
}

export type OverlayItem = TextItem | ImageItem | InkItem | HighlightItem | ShapeItem;
export type Tool = "none" | "text" | "draw" | "erase" | "measure" | "area" | "calibrate";

export interface Pen {
  color: string;
  width: number;
}

interface State {
  view: "hub" | "viewer";
  doc: DocumentInfo | null;
  docVersion: number;
  pageCount: number;
  currentPage: number;
  scale: number;
  rotation: number;
  sidebarOpen: boolean;
  findOpen: boolean;
  tool: Tool;
  pen: Pen;
  items: OverlayItem[];
  selectedId: string | null;
  past: OverlayItem[][];
  future: OverlayItem[][];
  formsDirty: boolean;
  pagesDirty: boolean;
  busy: string | null;
}

interface Actions {
  showHub(): void;
  showViewer(doc: DocumentInfo): void;
  setDoc(doc: DocumentInfo): void;
  documentLoaded(pageCount: number): void;
  setPage(page: number): void;
  setScale(scale: number): void;
  setRotation(rotation: number): void;
  toggleSidebar(): void;
  setFindOpen(open: boolean): void;
  setTool(tool: Tool): void;
  setPen(patch: Partial<Pen>): void;
  setBusy(label: string | null): void;
  /** Adds an item as one undo step; `select` also selects it (not wanted while drawing). */
  addItem(item: OverlayItem, select?: boolean): void;
  updateItem(id: string, patch: Partial<OverlayItem>, record?: boolean): void;
  removeItem(id: string, record?: boolean): void;
  select(id: string | null): void;
  checkpoint(): void;
  undo(): void;
  redo(): void;
  markFormsDirty(): void;
  markPagesDirty(): void;
  /** Moves every pending item (and its undo history) by `offset` pages, after pages were added in front. */
  /** Moves pending items on pages from `fromPage` (0-based, default all) down by `offset`. */
  shiftPages(offset: number, fromPage?: number): void;
  resetEdits(): void;
}

const HISTORY_LIMIT = 100;
const PEN_KEY = "tantou.pen";

/** The pen last used, so drawing picks up where it left off. */
function loadPen(): Pen {
  const fallback: Pen = { color: INK_COLORS[0][0], width: PEN_WIDTHS[1].width };
  try {
    const saved = JSON.parse(localStorage.getItem(PEN_KEY) ?? "null") as Partial<Pen> | null;
    const color = INK_COLORS.find(([c]) => c === saved?.color)?.[0];
    const width = PEN_WIDTHS.find((p) => p.width === saved?.width)?.width;
    return { color: color ?? fallback.color, width: width ?? fallback.width };
  } catch {
    return fallback;
  }
}

export const useStore = create<State & Actions>()((set, get) => ({
  view: "hub",
  doc: null,
  docVersion: 0,
  pageCount: 0,
  currentPage: 1,
  scale: 1,
  rotation: 0,
  sidebarOpen: false,
  findOpen: false,
  tool: "none",
  pen: loadPen(),
  items: [],
  selectedId: null,
  past: [],
  future: [],
  formsDirty: false,
  pagesDirty: false,
  busy: null,

  showHub: () => set({ view: "hub", doc: null, pageCount: 0, findOpen: false, ...cleanEdits() }),
  showViewer: (doc) => set({ view: "viewer", doc, currentPage: 1, rotation: 0, findOpen: false, ...cleanEdits() }),
  setDoc: (doc) => set({ doc }),
  documentLoaded: (pageCount) => set((s) => ({ pageCount, docVersion: s.docVersion + 1 })),
  setPage: (currentPage) => set({ currentPage }),
  setScale: (scale) => set({ scale }),
  setRotation: (rotation) => set({ rotation }),
  toggleSidebar: () => set((s) => ({ sidebarOpen: !s.sidebarOpen })),
  setFindOpen: (findOpen) => set({ findOpen }),
  setTool: (tool) => set((s) => ({ tool, selectedId: null, items: dropEmptyText(s.items, null) })),
  setPen: (patch) =>
    set((s) => {
      const pen = { ...s.pen, ...patch };
      try {
        localStorage.setItem(PEN_KEY, JSON.stringify(pen));
      } catch {
        // Remembering the pen is a convenience; drawing works without it.
      }
      return { pen };
    }),
  setBusy: (busy) => set({ busy }),

  addItem: (item, select = true) => {
    set((s) => ({ items: dropEmptyText(s.items, null) }));
    get().checkpoint();
    set((s) => ({ items: [...s.items, item], selectedId: select ? item.id : s.selectedId }));
  },
  updateItem: (id, patch, record = false) => {
    if (record) get().checkpoint();
    set((s) => ({ items: s.items.map((it) => (it.id === id ? ({ ...it, ...patch } as OverlayItem) : it)) }));
  },
  removeItem: (id, record = true) => {
    if (record) get().checkpoint();
    set((s) => ({ items: s.items.filter((it) => it.id !== id), selectedId: s.selectedId === id ? null : s.selectedId }));
  },
  // A text box left empty disappears once it is no longer selected.
  select: (selectedId) => set((s) => ({ selectedId, items: dropEmptyText(s.items, selectedId) })),
  checkpoint: () => set((s) => ({ past: [...s.past, s.items].slice(-HISTORY_LIMIT), future: [] })),
  undo: () =>
    set((s) => {
      const previous = s.past.at(-1);
      if (!previous) return s;
      return { items: previous, past: s.past.slice(0, -1), future: [s.items, ...s.future], selectedId: null };
    }),
  redo: () =>
    set((s) => {
      const [next, ...rest] = s.future;
      if (!next) return s;
      return { items: next, past: [...s.past, s.items], future: rest, selectedId: null };
    }),
  markFormsDirty: () => set({ formsDirty: true }),
  markPagesDirty: () => set({ pagesDirty: true }),
  shiftPages: (offset, fromPage = 0) =>
    set((s) => {
      if (!offset) return s;
      const move = (items: OverlayItem[]) => items.map((it) => (it.page >= fromPage ? { ...it, page: it.page + offset } : it));
      return { items: move(s.items), past: s.past.map(move), future: s.future.map(move) };
    }),
  resetEdits: () => set(cleanEdits()),
}));

function cleanEdits(): Partial<State> {
  return { items: [], selectedId: null, past: [], future: [], formsDirty: false, pagesDirty: false, tool: "none" };
}

function dropEmptyText(items: OverlayItem[], keepId: string | null): OverlayItem[] {
  const kept = items.filter((it) => it.kind !== "text" || it.text.trim().length > 0 || it.id === keepId);
  return kept.length === items.length ? items : kept;
}

/** Items that would change the file if saved now (empty text boxes don't count). */
export function pendingItems(items: OverlayItem[]): OverlayItem[] {
  return items.filter((it) => it.kind !== "text" || it.text.trim().length > 0);
}

export function isDirty(s: Pick<State, "items" | "formsDirty" | "pagesDirty">): boolean {
  return s.formsDirty || s.pagesDirty || pendingItems(s.items).length > 0;
}

let counter = 0;
export const newId = () => `item-${Date.now().toString(36)}-${(counter++).toString(36)}`;
