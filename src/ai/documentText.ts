// The open document as the assistant sees it: each page's text, its size,
// and where words sit on the page. Positions are in base space (points from
// the page's top-left corner, the page's own /Rotate applied), the same space
// overlay items use, so a found word can be written next to directly.
import type { PDFDocumentProxy } from "pdfjs-dist";
import type { TextItem } from "pdfjs-dist/types/src/display/api";
import { controller } from "../actions";
import { backend } from "../backend";
import { openPdf } from "../pdf/pdfjs";
import { useStore } from "../store";
import { samePath } from "./openDocuments";

export interface PageText {
  /** 1-based. */
  page: number;
  width: number;
  height: number;
  /** Tidied text, for the model. */
  text: string;
  /** Text exactly as extracted; `runs` index into it. */
  raw: string;
  /** Where each item's characters sit in `raw`, with its box on the page (base space). */
  runs: Run[];
}

interface Run {
  start: number;
  end: number;
  /** Corners at the start and end of the baseline span, bottom and top: [x, y] pairs. */
  corners: { origin: [number, number]; along: [number, number]; up: [number, number] };
}

export interface TextMatch {
  page: number;
  x: number;
  y: number;
  width: number;
  height: number;
  context: string;
}

let cache: { doc: PDFDocumentProxy; pages: Promise<PageText[]> } | null = null;

/** Text of the PDFs open in other tabs, by path, for the length of a turn. */
const others = new Map<string, Promise<PageText[]>>();

/** Other tabs' files may have changed since: the next turn reads them again. */
export const forgetOtherDocuments = () => others.clear();

async function readOther(path: string): Promise<PageText[]> {
  const doc = await openPdf(await backend.readPdfFile(path)).promise;
  try {
    return await textOf(doc);
  } finally {
    void doc.loadingTask.destroy();
  }
}

/** Text of every page of the focused document (extracted once per loaded document), or of another open PDF. */
export function documentPages(path?: string): Promise<PageText[]> {
  if (path && !samePath(path, useStore.getState().doc?.path)) {
    const key = path.toLowerCase();
    let pages = others.get(key);
    if (!pages) {
      pages = readOther(path);
      others.set(key, pages);
      pages.catch(() => others.delete(key));
    }
    return pages;
  }
  const doc = controller.document;
  if (!doc) return Promise.resolve([]);
  if (cache?.doc !== doc) cache = { doc, pages: textOf(doc) };
  return cache.pages;
}

/** Text of every page of a loaded PDF. */
export async function textOf(doc: PDFDocumentProxy): Promise<PageText[]> {
  const pages: PageText[] = [];
  for (let n = 1; n <= doc.numPages; n++) {
    const page = await doc.getPage(n);
    // Scale 1 with the page's own rotation: exactly the overlay items' base space.
    const viewport = page.getViewport({ scale: 1 });
    const content = await page.getTextContent();
    let text = "";
    const runs: Run[] = [];
    for (const item of content.items) {
      if (!("str" in item)) continue;
      const run = runOf(item, (x, y) => viewport.convertToViewportPoint(x, y) as [number, number]);
      if (item.str) {
        runs.push({ start: text.length, end: text.length + item.str.length, corners: run });
        text += item.str;
      }
      if (item.hasEOL) text += "\n";
      else if (item.str && !/\s$/.test(item.str)) text += " ";
    }
    // No page.cleanup(): the viewer shares these page objects and their caches.
    pages.push({ page: n, width: viewport.width, height: viewport.height, text: tidy(text), raw: text, runs });
  }
  return pages;
}

/** Drops trailing spaces and extra blank lines (for the model only: it shifts offsets). */
function tidy(text: string): string {
  return text.replace(/[ \t]+\n/g, "\n").replace(/\n{3,}/g, "\n\n").trimEnd();
}

function runOf(item: TextItem, toBase: (x: number, y: number) => [number, number]): Run["corners"] {
  const [a, b, c, d, e, f] = item.transform as number[];
  const fontHeight = Math.hypot(c, d) || item.height || 1;
  const along = Math.hypot(a, b) || 1;
  // Unit vectors along the baseline and up the glyphs, in PDF user space.
  const ux = a / along;
  const uy = b / along;
  const vx = c / fontHeight;
  const vy = d / fontHeight;
  const descent = 0.22 * fontHeight;
  const ascent = 0.82 * fontHeight;
  const point = (t: number, s: number) => toBase(e + ux * item.width * t + vx * s, f + uy * item.width * t + vy * s);
  return { origin: point(0, -descent), along: point(1, -descent), up: point(0, ascent) };
}

/** Finds `query` (case-insensitive, any whitespace between words) in every page. */
export async function findText(query: string, path?: string, limit = 20): Promise<TextMatch[]> {
  const words = query.trim().split(/\s+/).filter(Boolean).map(escapeRegExp);
  if (!words.length) return [];
  const pattern = new RegExp(words.join("\\s+"), "gi");
  const matches: TextMatch[] = [];
  for (const page of await documentPages(path)) {
    for (const hit of page.raw.matchAll(pattern)) {
      const start = hit.index ?? 0;
      const box = boxOf(page, start, start + hit[0].length);
      if (box) {
        const context = page.raw.slice(Math.max(0, start - 40), start + hit[0].length + 40).replace(/\s+/g, " ").trim();
        matches.push({ page: page.page, ...box, context });
      }
      if (matches.length >= limit) return matches;
    }
  }
  return matches;
}

/** Bounding box (base space) of the characters [start, end) of a page's text. */
function boxOf(page: PageText, start: number, end: number): { x: number; y: number; width: number; height: number } | null {
  let x0 = Infinity;
  let y0 = Infinity;
  let x1 = -Infinity;
  let y1 = -Infinity;
  for (const run of page.runs) {
    if (run.end <= start || run.start >= end) continue;
    const length = Math.max(1, run.end - run.start);
    const t0 = Math.max(0, (start - run.start) / length);
    const t1 = Math.min(1, (end - run.start) / length);
    const { origin, along, up } = run.corners;
    // Points on the run's parallelogram at t0/t1, bottom and top.
    for (const t of [t0, t1]) {
      for (const top of [0, 1]) {
        const x = origin[0] + (along[0] - origin[0]) * t + (up[0] - origin[0]) * top;
        const y = origin[1] + (along[1] - origin[1]) * t + (up[1] - origin[1]) * top;
        x0 = Math.min(x0, x);
        y0 = Math.min(y0, y);
        x1 = Math.max(x1, x);
        y1 = Math.max(y1, y);
      }
    }
  }
  if (!Number.isFinite(x0)) return null;
  const round = (v: number) => Math.round(v * 10) / 10;
  return { x: round(x0), y: round(y0), width: round(x1 - x0), height: round(y1 - y0) };
}

function escapeRegExp(text: string): string {
  return text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}
