// Rendering outside the main viewer: thumbnails, print pages, and the edit
// operations the Rust engine writes into the file.
import { AnnotationMode, type PDFDocumentProxy } from "pdfjs-dist";
import { backend, fontFile, type EditOp, type FontInfo } from "../backend";
import type { InkItem, OverlayItem, ShapeItem, TextItem } from "../store";
import { baselineOffsetEm, frameToMatrix, imageMatrix, isWinAnsi, LINE_HEIGHT, TEXT_FONT, textMatrix } from "./geometry";
import { inkCurves, inkSvgPath } from "./ink";
import { shapePath, shapeStrokes } from "./shapes";

/** Pixels per point when text has to be drawn as an image (non-Latin scripts): ~290 dpi. */
const TEXT_RASTER_SCALE = 4;
/** Print resolution. */
const PRINT_DPI = 200;

function context2d(canvas: HTMLCanvasElement): CanvasRenderingContext2D {
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("Canvas is unavailable.");
  return ctx;
}

/** Renders one page (1-based) to a canvas `cssWidth` CSS pixels wide. */
export async function renderPage(doc: PDFDocumentProxy, pageNumber: number, cssWidth: number, canvas = document.createElement("canvas")) {
  const page = await doc.getPage(pageNumber);
  const base = page.getViewport({ scale: 1 });
  const viewport = page.getViewport({ scale: (cssWidth * window.devicePixelRatio) / base.width });
  canvas.width = Math.max(1, Math.round(viewport.width));
  canvas.height = Math.max(1, Math.round(viewport.height));
  const ctx = context2d(canvas);
  ctx.fillStyle = "#ffffff";
  ctx.fillRect(0, 0, canvas.width, canvas.height);
  await page.render({ canvas, viewport, annotationMode: AnnotationMode.ENABLE }).promise;
  return { canvas, aspect: base.width / base.height };
}

/** First-page preview for the hub, as a compact data URL. */
export async function thumbnailDataUrl(doc: PDFDocumentProxy): Promise<string> {
  const { canvas } = await renderPage(doc, 1, 200);
  return canvas.toDataURL("image/webp", 0.82);
}

function hexToRgb(hex: string): [number, number, number] {
  const n = parseInt(hex.replace("#", ""), 16);
  return [((n >> 16) & 255) / 255, ((n >> 8) & 255) / 255, (n & 255) / 255].map((v) => Math.round(v * 1000) / 1000) as [number, number, number];
}

function textLines(item: TextItem): string[] {
  return item.text.replace(/\t/g, "    ").replace(/\s+$/, "").split("\n");
}

const loadedFaces = new Set<string>();

/** Makes a downloaded font usable on screen (installed ones already are). */
export async function loadFontFace(font: FontInfo): Promise<void> {
  if (font.source !== "downloaded" || loadedFaces.has(font.path)) return;
  loadedFaces.add(font.path);
  try {
    const data = await backend.fontsBytes(font.path);
    const variable = (font.variations ?? []).length > 0;
    const face = new FontFace(font.family.replace(/"/g, ""), data as Uint8Array<ArrayBuffer>, {
      weight: variable ? "100 900" : font.bold ? "700" : "400",
      style: font.italic ? "italic" : "normal",
    });
    document.fonts.add(await face.load());
  } catch {
    loadedFaces.delete(font.path);
  }
}

/** The CSS font of a text item: its chosen font, else the built-in one. */
export function cssFont(font: FontInfo | undefined): { fontFamily: string; fontWeight: number; fontStyle: string } {
  if (!font) return { fontFamily: TEXT_FONT, fontWeight: 400, fontStyle: "normal" };
  const weight = font.variations?.find(([axis]) => axis === "wght")?.[1] ?? (font.bold ? 700 : 400);
  return { fontFamily: `"${font.family.replace(/"/g, "")}", ${TEXT_FONT}`, fontWeight: weight, fontStyle: font.italic ? "italic" : "normal" };
}

/** Draws text exactly as the editor lays it out: same font, line height and baseline. */
function drawText(ctx: CanvasRenderingContext2D, lines: string[], fontSize: number, color: string, x: number, y: number, k: number, font?: FontInfo) {
  const css = cssFont(font);
  ctx.font = `${css.fontStyle} ${css.fontWeight} ${fontSize * k}px ${css.fontFamily}`;
  ctx.fillStyle = color;
  ctx.textBaseline = "alphabetic";
  const baseline = baselineOffsetEm() * fontSize;
  lines.forEach((line, i) => ctx.fillText(line, x * k, (y + baseline + i * fontSize * LINE_HEIGHT) * k));
}

/** Draws a shape exactly as the editor shows it and the engine writes it. */
function drawShape(ctx: CanvasRenderingContext2D, item: ShapeItem, k: number) {
  ctx.save();
  ctx.translate(item.x * k, item.y * k);
  ctx.scale(k, k);
  ctx.lineWidth = item.width;
  ctx.lineCap = "round";
  ctx.lineJoin = "round";
  ctx.strokeStyle = item.color;
  ctx.stroke(new Path2D(shapePath(item)));
  ctx.restore();
}

/** Draws a stroke exactly as the editor shows it and the engine writes it. */
function drawInk(ctx: CanvasRenderingContext2D, item: InkItem, k: number) {
  ctx.save();
  ctx.translate(item.x * k, item.y * k);
  ctx.scale(k, k);
  ctx.lineWidth = item.width;
  ctx.lineCap = "round";
  ctx.lineJoin = "round";
  ctx.strokeStyle = item.color;
  ctx.stroke(new Path2D(inkSvgPath(inkCurves(item.points))));
  ctx.restore();
}

function rasterizeText(lines: string[], fontSize: number, color: string) {
  const ctx = context2d(document.createElement("canvas"));
  ctx.font = `${fontSize}px ${TEXT_FONT}`;
  const w = Math.max(...lines.map((l) => ctx.measureText(l).width), 1);
  const h = lines.length * fontSize * LINE_HEIGHT;
  const canvas = document.createElement("canvas");
  canvas.width = Math.ceil(w * TEXT_RASTER_SCALE);
  canvas.height = Math.ceil(h * TEXT_RASTER_SCALE);
  drawText(context2d(canvas), lines, fontSize, color, 0, 0, TEXT_RASTER_SCALE);
  return { png: canvas.toDataURL("image/png").split(",")[1] ?? "", w: canvas.width / TEXT_RASTER_SCALE, h: canvas.height / TEXT_RASTER_SCALE };
}

async function pngBase64(src: string): Promise<string> {
  if (src.startsWith("data:image/png;base64,")) return src.slice("data:image/png;base64,".length);
  const img = await loadImage(src);
  const canvas = document.createElement("canvas");
  canvas.width = img.naturalWidth;
  canvas.height = img.naturalHeight;
  context2d(canvas).drawImage(img, 0, 0);
  return canvas.toDataURL("image/png").split(",")[1] ?? "";
}

function loadImage(src: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error("Couldn't read the image."));
    img.src = src;
  });
}

/** Translates overlay items into engine operations (Builder). */
export async function buildEditOps(doc: PDFDocumentProxy, items: OverlayItem[]): Promise<EditOp[]> {
  const ops: EditOp[] = [];
  for (const item of items) {
    const viewport = (await doc.getPage(item.page + 1)).getViewport({ scale: 1 });
    if (item.kind === "image") {
      ops.push({ kind: "image", pageIndex: item.page, matrix: imageMatrix(viewport, item.x, item.y, item.w, item.h), png: await pngBase64(item.src) });
      continue;
    }
    if (item.kind === "highlight") {
      // Each rectangle becomes a quad in user space: upper-left, upper-right, lower-left, lower-right.
      const quads: number[][] = [];
      for (let i = 0; i + 4 <= item.rects.length; i += 4) {
        const [x, y, w, h] = item.rects.slice(i, i + 4);
        quads.push([...viewport.convertToPdfPoint(x, y), ...viewport.convertToPdfPoint(x + w, y), ...viewport.convertToPdfPoint(x, y + h), ...viewport.convertToPdfPoint(x + w, y + h)]);
      }
      if (quads.length) ops.push({ kind: "highlight", pageIndex: item.page, quads, color: hexToRgb(item.color) });
      continue;
    }
    if (item.kind === "shape") {
      const matrix = frameToMatrix(viewport, [item.x, item.y], [item.x + 1, item.y], [item.x, item.y + 1]);
      ops.push({ kind: "ink", pageIndex: item.page, matrix, color: hexToRgb(item.color), width: item.width, strokes: shapeStrokes(item) });
      continue;
    }
    if (item.kind === "ink") {
      // Stroke space is base space shifted to the item's box: x right, y down, 1 unit = 1 pt.
      const matrix = frameToMatrix(viewport, [item.x, item.y], [item.x + 1, item.y], [item.x, item.y + 1]);
      ops.push({ kind: "ink", pageIndex: item.page, matrix, color: hexToRgb(item.color), width: item.width, strokes: [inkCurves(item.points)] });
      continue;
    }
    const lines = textLines(item);
    const joined = lines.join("\n");
    if (!joined.trim()) continue;
    // A chosen font, or for text the built-in font can't show, an installed
    // font that has every character; real text either way.
    let font: FontInfo | null = null;
    if (item.font || !isWinAnsi(joined)) {
      const pick = (family?: string) => backend.fontsPick(joined, family, item.font?.bold, item.font?.italic).catch(() => null);
      font = (item.font ? await pick(item.font.family) : null) ?? (await pick());
    }
    if (font || isWinAnsi(joined)) {
      const baseline = item.y + baselineOffsetEm() * item.fontSize;
      ops.push({
        kind: "text",
        pageIndex: item.page,
        matrix: textMatrix(viewport, item.x, baseline),
        fontSize: item.fontSize,
        lineHeight: item.fontSize * LINE_HEIGHT,
        color: hexToRgb(item.color),
        lines,
        ...(font ? { font: fontFile(font) } : {}),
      });
    } else {
      const { png, w, h } = rasterizeText(lines, item.fontSize, item.color);
      ops.push({ kind: "image", pageIndex: item.page, matrix: imageMatrix(viewport, item.x, item.y, w, h), png });
    }
  }
  return ops;
}

/** Marked text: the colour multiplied over the page, so the text stays dark. */
function drawHighlight(ctx: CanvasRenderingContext2D, rects: number[], color: string, k: number): void {
  ctx.save();
  ctx.globalCompositeOperation = "multiply";
  ctx.fillStyle = color;
  for (let i = 0; i + 4 <= rects.length; i += 4) ctx.fillRect(rects[i] * k, rects[i + 1] * k, rects[i + 2] * k, rects[i + 3] * k);
  ctx.restore();
}

function rotateQuarter(source: HTMLCanvasElement): HTMLCanvasElement {
  const out = document.createElement("canvas");
  out.width = source.height;
  out.height = source.width;
  const ctx = context2d(out);
  ctx.translate(out.width, 0);
  ctx.rotate(Math.PI / 2);
  ctx.drawImage(source, 0, 0);
  return out;
}

/** Prints through the system dialog: pages are rendered at 200 dpi with unsaved edits drawn on top. */
export async function printDocument(
  doc: PDFDocumentProxy,
  items: OverlayItem[],
  progress: (page: number, total: number) => void,
  /** The viewer's layer visibility, so layers hidden on screen stay hidden on paper. */
  layers?: Promise<unknown> | null,
): Promise<void> {
  const container = document.getElementById("print-container");
  if (!container) return;
  container.replaceChildren();
  const urls: string[] = [];
  const images: HTMLImageElement[] = [];
  const k = PRINT_DPI / 72;
  const first = (await doc.getPage(1)).getViewport({ scale: 1 });
  const landscape = first.width > first.height;
  for (let n = 1; n <= doc.numPages; n++) {
    progress(n, doc.numPages);
    const page = await doc.getPage(n);
    const viewport = page.getViewport({ scale: k });
    const canvas = document.createElement("canvas");
    canvas.width = Math.round(viewport.width);
    canvas.height = Math.round(viewport.height);
    const ctx = context2d(canvas);
    ctx.fillStyle = "#ffffff";
    ctx.fillRect(0, 0, canvas.width, canvas.height);
        await page.render({ canvas, viewport, intent: "print", annotationMode: AnnotationMode.ENABLE_STORAGE, ...(layers ? { optionalContentConfigPromise: layers as never } : {}) }).promise;
    for (const item of items.filter((it) => it.page === n - 1)) {
      if (item.kind === "text") drawText(ctx, textLines(item), item.fontSize, item.color, item.x, item.y, k, item.font);
      else if (item.kind === "ink") drawInk(ctx, item, k);
      else if (item.kind === "shape") drawShape(ctx, item, k);
      else if (item.kind === "highlight") drawHighlight(ctx, item.rects, item.color, k);
      else ctx.drawImage(await loadImage(item.src), item.x * k, item.y * k, item.w * k, item.h * k);
    }
    // Pages whose orientation differs from the first are turned to fill the same sheet.
    const sheetCanvas = viewport.width > viewport.height === landscape ? canvas : rotateQuarter(canvas);
    const blob = await new Promise<Blob | null>((resolve) => sheetCanvas.toBlob(resolve, "image/png"));
    sheetCanvas.width = sheetCanvas.height = 0;
    canvas.width = canvas.height = 0;
    if (!blob) throw new Error("Couldn't prepare the page for printing.");
    const url = URL.createObjectURL(blob);
    urls.push(url);
    const sheet = document.createElement("div");
    sheet.className = "print-page";
    const img = document.createElement("img");
    img.src = url;
    images.push(img);
    sheet.append(img);
    container.append(sheet);
    page.cleanup();
  }
  await Promise.all(images.map((img) => img.decode().catch(() => undefined)));
  const style = document.createElement("style");
  // The paper size stays the printer's choice; each page is scaled to fit it.
  style.textContent = `@page { margin: 0; ${landscape ? "size: landscape;" : ""} }`;
  document.head.append(style);
  const cleanup = () => {
    style.remove();
    container.replaceChildren();
    urls.forEach((url) => URL.revokeObjectURL(url));
  };
  window.addEventListener("afterprint", cleanup, { once: true });
  window.print();
}
