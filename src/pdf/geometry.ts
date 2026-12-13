// Coordinate helpers. "Base" space = the page as pdf.js shows it at 100% with
// only the page's own /Rotate applied, in PDF points, origin top-left, y down.
import type { PageViewport } from "pdfjs-dist";
import type { Matrix } from "../backend";

/** Font stack for added text. Arial is metric-compatible with the PDF's built-in Helvetica. */
export const TEXT_FONT = "Arial, 'Yu Gothic UI', 'Meiryo UI', 'Segoe UI', sans-serif";
export const LINE_HEIGHT = 1.2;

let baselineEm: number | null = null;

/** Distance from the top of a text box's first line to its baseline, in ems (matches CSS layout). */
export function baselineOffsetEm(): number {
  if (baselineEm !== null) return baselineEm;
  const ctx = document.createElement("canvas").getContext("2d");
  if (!ctx) return 0.95;
  ctx.font = `100px ${TEXT_FONT}`;
  const m = ctx.measureText("Hg");
  const ascent = m.fontBoundingBoxAscent / 100;
  const descent = m.fontBoundingBoxDescent / 100;
  baselineEm = (LINE_HEIGHT - (ascent + descent)) / 2 + ascent;
  return baselineEm;
}

/** Maps three base-space points (origin, +x, +y of a local frame) into a PDF matrix. */
export function frameToMatrix(
  viewport: PageViewport,
  origin: [number, number],
  xAxis: [number, number],
  yAxis: [number, number],
): Matrix {
  const [ox, oy] = viewport.convertToPdfPoint(origin[0], origin[1]);
  const [xx, xy] = viewport.convertToPdfPoint(xAxis[0], xAxis[1]);
  const [yx, yy] = viewport.convertToPdfPoint(yAxis[0], yAxis[1]);
  return [xx - ox, xy - oy, yx - ox, yy - oy, ox, oy].map((v) => Math.round(v * 10000) / 10000) as Matrix;
}

/** Matrix drawing an image's unit square into the base-space box (x, y, w, h). */
export function imageMatrix(viewport: PageViewport, x: number, y: number, w: number, h: number): Matrix {
  // Image space: (0,0) bottom-left, (1,0) bottom-right, (0,1) top-left.
  return frameToMatrix(viewport, [x, y + h], [x + w, y + h], [x, y]);
}

/** Text space whose origin is the baseline start (bx, by), x to the right and y up, 1 unit = 1 pt. */
export function textMatrix(viewport: PageViewport, bx: number, by: number): Matrix {
  return frameToMatrix(viewport, [bx, by], [bx + 1, by], [bx, by - 1]);
}

/**
 * CSS transform that rotates an overlay laid out in base space (size w × h, in px)
 * to follow the viewer's extra rotation.
 */
export function overlayTransform(rotation: number, w: number, h: number): string {
  switch (((rotation % 360) + 360) % 360) {
    case 90:
      return `translate(${h}px, 0) rotate(90deg)`;
    case 180:
      return `translate(${w}px, ${h}px) rotate(180deg)`;
    case 270:
      return `translate(0, ${w}px) rotate(270deg)`;
    default:
      return "none";
  }
}

/** Converts a point inside the (view-rotated) page box, in base units, back to base space. */
export function displayToBase(px: number, py: number, rotation: number, w: number, h: number): [number, number] {
  switch (((rotation % 360) + 360) % 360) {
    case 90:
      return [py, h - px];
    case 180:
      return [w - px, h - py];
    case 270:
      return [w - py, px];
    default:
      return [px, py];
  }
}

const SPECIAL_WINANSI = new Set([
  0x20ac, 0x201a, 0x0192, 0x201e, 0x2026, 0x2020, 0x2021, 0x02c6, 0x2030, 0x0160, 0x2039, 0x0152, 0x017d, 0x2018,
  0x2019, 0x201c, 0x201d, 0x2022, 0x2013, 0x2014, 0x02dc, 0x2122, 0x0161, 0x203a, 0x0153, 0x017e, 0x0178,
]);

/** True when the PDF's built-in Helvetica (WinAnsi) can draw every character. */
export function isWinAnsi(text: string): boolean {
  for (const ch of text) {
    const c = ch.codePointAt(0) ?? 0;
    const ok = (c >= 0x20 && c <= 0x7e) || (c >= 0xa0 && c <= 0xff) || SPECIAL_WINANSI.has(c) || c === 0x0a;
    if (!ok) return false;
  }
  return true;
}
