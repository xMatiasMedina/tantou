// Highlighting selected text, and finding the highlight under the pointer.
//
// A new highlight is an overlay item like a text box (undoable, saved as a PDF highlight
// annotation). A highlight already saved in the document is recoloured or removed as a
// document change, like rotating a page.
import { controller, editAnnotations, pageBaseSize } from "./actions";
import { defaultHighlightColor } from "./highlightColors";
import { displayToBase } from "./pdf/geometry";
import { newId, useStore, type HighlightItem } from "./store";

type Rect = { x: number; y: number; w: number; h: number };

/** What was right-clicked: a highlight not saved yet, or one saved in the document. */
export type HighlightTarget =
  | { kind: "item"; id: string; color: string }
  | { kind: "saved"; page: number; annotation: [number, number]; color: string };

/** The page under a screen point, and that point in the page's base space and as shown. */
function pageAt(clientX: number, clientY: number, from: Element | null) {
  const pageEl = from?.closest<HTMLElement>(".page[data-page-number]") ?? document.elementsFromPoint(clientX, clientY).map((el) => el.closest<HTMLElement>(".page[data-page-number]")).find(Boolean);
  if (!pageEl) return null;
  const page = Number(pageEl.dataset.pageNumber) - 1;
  const view = controller.pageView(page);
  const base = pageBaseSize(page);
  if (!view || !base) return null;
  const box = pageEl.getBoundingClientRect();
  const k = view.viewport.scale;
  const shown = { x: clientX - box.left, y: clientY - box.top };
  const [bx, by] = displayToBase(shown.x / k, shown.y / k, useStore.getState().rotation, base.w, base.h);
  return { page, pageEl, base: { x: bx, y: by }, shown, k, size: base };
}

/** The selected text's line boxes, per page, in base space. */
function selectedRects(container: HTMLElement): Map<number, Rect[]> {
  const out = new Map<number, Rect[]>();
  const selection = window.getSelection();
  if (!selection || selection.isCollapsed) return out;
  const rotation = useStore.getState().rotation;
  for (let r = 0; r < selection.rangeCount; r++) {
    const range = selection.getRangeAt(r);
    const root = range.commonAncestorContainer;
    const walker = document.createTreeWalker(root.nodeType === Node.TEXT_NODE ? (root.parentNode ?? root) : root, NodeFilter.SHOW_TEXT);
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      const text = node as Text;
      const layer = text.parentElement?.closest(".textLayer");
      if (!layer || !container.contains(layer) || !range.intersectsNode(text)) continue;
      const start = text === range.startContainer ? range.startOffset : 0;
      const end = text === range.endContainer ? range.endOffset : text.length;
      if (end <= start || !text.data.slice(start, end).trim()) continue;
      const pageEl = layer.closest<HTMLElement>(".page[data-page-number]");
      if (!pageEl) continue;
      const page = Number(pageEl.dataset.pageNumber) - 1;
      const view = controller.pageView(page);
      const base = pageBaseSize(page);
      if (!view || !base) continue;
      const k = view.viewport.scale;
      const box = pageEl.getBoundingClientRect();
      const part = document.createRange();
      part.setStart(text, start);
      part.setEnd(text, end);
      for (const rect of part.getClientRects()) {
        if (rect.width < 0.5 || rect.height < 0.5) continue;
        const [ax, ay] = displayToBase((rect.left - box.left) / k, (rect.top - box.top) / k, rotation, base.w, base.h);
        const [bx, by] = displayToBase((rect.right - box.left) / k, (rect.bottom - box.top) / k, rotation, base.w, base.h);
        const list = out.get(page) ?? [];
        list.push({ x: Math.min(ax, bx), y: Math.min(ay, by), w: Math.abs(bx - ax), h: Math.abs(by - ay) });
        out.set(page, list);
      }
    }
  }
  for (const [page, rects] of out) out.set(page, mergeLines(rects));
  return out;
}

/** Joins the boxes of one line (pieces of neighbouring words) into one, so colour never doubles. */
export function mergeLines(rects: Rect[]): Rect[] {
  const merged: Rect[] = [];
  for (const rect of [...rects].sort((a, b) => a.y - b.y || a.x - b.x)) {
    const line = merged.find((m) => {
      const overlap = Math.min(m.y + m.h, rect.y + rect.h) - Math.max(m.y, rect.y);
      const gap = Math.max(rect.x - (m.x + m.w), m.x - (rect.x + rect.w));
      return overlap > 0.5 * Math.min(m.h, rect.h) && gap < 0.6 * Math.max(m.h, rect.h);
    });
    if (!line) {
      merged.push({ ...rect });
      continue;
    }
    const x = Math.min(line.x, rect.x);
    const y = Math.min(line.y, rect.y);
    line.w = Math.max(line.x + line.w, rect.x + rect.w) - x;
    line.h = Math.max(line.y + line.h, rect.y + rect.h) - y;
    line.x = x;
    line.y = y;
  }
  return merged;
}

/** True when there is selected text in the document to highlight. */
export function hasSelectedText(container: HTMLElement): boolean {
  return selectedRects(container).size > 0;
}

/** Highlights the selected text (one item per page), then clears the selection. */
export function highlightSelection(container: HTMLElement, color = defaultHighlightColor()): void {
  const pages = selectedRects(container);
  if (!pages.size) return;
  const s = useStore.getState();
  s.checkpoint();
  for (const [page, rects] of pages) {
    const x = Math.min(...rects.map((r) => r.x));
    const y = Math.min(...rects.map((r) => r.y));
    const w = Math.max(...rects.map((r) => r.x + r.w)) - x;
    const h = Math.max(...rects.map((r) => r.y + r.h)) - y;
    const item: HighlightItem = { id: newId(), kind: "highlight", page, x, y, w, h, rects: rects.flatMap((r) => [r.x, r.y, r.w, r.h]), color };
    useStore.setState((st) => ({ items: [...st.items, item] }));
  }
  window.getSelection()?.removeAllRanges();
}

/** The highlight under a screen point: an unsaved one first, else one saved in the document. */
export async function highlightAt(clientX: number, clientY: number, from: Element | null): Promise<HighlightTarget | null> {
  const at = pageAt(clientX, clientY, from);
  if (!at) return null;
  const { x, y } = at.base;
  const items = useStore.getState().items;
  for (let i = items.length - 1; i >= 0; i--) {
    const item = items[i];
    if (item.kind !== "highlight" || item.page !== at.page) continue;
    for (let j = 0; j + 4 <= item.rects.length; j += 4) {
      const [rx, ry, rw, rh] = item.rects.slice(j, j + 4);
      if (x >= rx && x <= rx + rw && y >= ry && y <= ry + rh) return { kind: "item", id: item.id, color: item.color };
    }
  }
  const saved = (await controller.savedHighlightsAt(at.page, at.shown.x, at.shown.y)).at(-1);
  const id = saved && /^(\d+)R(\d*)$/.exec(saved.id);
  if (!saved || !id) return null;
  return { kind: "saved", page: at.page, annotation: [Number(id[1]), Number(id[2] || 0)], color: saved.color ? rgbHex(saved.color) : defaultHighlightColor() };
}

/** Gives a highlight a new colour. */
export async function recolorHighlight(target: HighlightTarget, color: string): Promise<void> {
  if (target.kind === "item") {
    useStore.getState().updateItem(target.id, { color }, true);
    return;
  }
  const [r, g, b] = [1, 3, 5].map((i) => parseInt(color.slice(i, i + 2), 16) / 255);
  await editAnnotations("Changing highlight…", [{ kind: "recolorAnnotation", pageIndex: target.page, annotation: target.annotation, color: [r, g, b] }]);
}

/** Removes a highlight. */
export async function removeHighlight(target: HighlightTarget): Promise<void> {
  if (target.kind === "item") {
    useStore.getState().removeItem(target.id);
    return;
  }
  await editAnnotations("Removing highlight…", [{ kind: "removeAnnotation", pageIndex: target.page, annotation: target.annotation }]);
}

function rgbHex(rgb: [number, number, number]): string {
  return `#${rgb.map((c) => Math.round(Math.max(0, Math.min(255, c))).toString(16).padStart(2, "0")).join("")}`;
}
