// Shapes (rectangle, ellipse, line, arrow) as strokes in the engine's ink
// format: a start point, then cubic segments (x1 y1 x2 y2 x y), relative to
// the shape's box. The same strokes are drawn on screen, on paper and into
// the file, so all three match.
import type { ShapeItem } from "../store";

export type ShapeKind = ShapeItem["shape"];

export const SHAPES: { shape: ShapeKind; name: string }[] = [
  { shape: "rect", name: "Rectangle" },
  { shape: "ellipse", name: "Ellipse" },
  { shape: "line", name: "Line" },
  { shape: "arrow", name: "Arrow" },
];

/** Shapes start in this red; the right-click menu changes it. */
export const SHAPE_RED = "#e02020";
export const SHAPE_WIDTHS = [1, 2, 3, 5, 8];

const round = (v: number) => Math.round(v * 100) / 100;
/** Control-point distance that makes four cubic curves a near-perfect ellipse. */
const KAPPA = 0.5522847498;

/** A straight segment written as a cubic. */
function segment(x0: number, y0: number, x1: number, y1: number): number[] {
  return [x0 + (x1 - x0) / 3, y0 + (y1 - y0) / 3, x0 + (2 * (x1 - x0)) / 3, y0 + (2 * (y1 - y0)) / 3, x1, y1];
}

function polyline(points: [number, number][]): number[] {
  const out = [...points[0]];
  for (let i = 1; i < points.length; i++) out.push(...segment(...points[i - 1], ...points[i]));
  return out;
}

/** Where a line or arrow starts and where it ends (an arrow's head), in its box. */
export function lineEnds(item: Pick<ShapeItem, "w" | "h" | "rising" | "flip">): [[number, number], [number, number]] {
  const left: [number, number] = [0, item.rising ? item.h : 0];
  const right: [number, number] = [item.w, item.rising ? 0 : item.h];
  return item.flip ? [right, left] : [left, right];
}

/** The strokes of a shape, relative to its box. */
export function shapeStrokes(item: ShapeItem): number[][] {
  const { w, h } = item;
  let strokes: number[][];
  switch (item.shape) {
    case "rect":
      strokes = [polyline([[0, 0], [w, 0], [w, h], [0, h], [0, 0]])];
      break;
    case "ellipse": {
      const [rx, ry, cx, cy] = [w / 2, h / 2, w / 2, h / 2];
      const [ox, oy] = [rx * KAPPA, ry * KAPPA];
      strokes = [
        [cx + rx, cy, cx + rx, cy + oy, cx + ox, cy + ry, cx, cy + ry, cx - ox, cy + ry, cx - rx, cy + oy, cx - rx, cy, cx - rx, cy - oy, cx - ox, cy - ry, cx, cy - ry, cx + ox, cy - ry, cx + rx, cy - oy, cx + rx, cy],
      ];
      break;
    }
    case "line":
    case "arrow": {
      const [[x0, y0], [x1, y1]] = lineEnds(item);
      strokes = [polyline([[x0, y0], [x1, y1]])];
      if (item.shape === "arrow") {
        const length = Math.hypot(x1 - x0, y1 - y0) || 1;
        const head = Math.min(length * 0.45, 8 + item.width * 3);
        const [ux, uy] = [(x1 - x0) / length, (y1 - y0) / length];
        const at = (angle: number): [number, number] => {
          const [c, s] = [Math.cos(angle), Math.sin(angle)];
          return [x1 - head * (ux * c - uy * s), y1 - head * (uy * c + ux * s)];
        };
        strokes.push(polyline([at(0.45), [x1, y1], at(-0.45)]));
      }
      break;
    }
  }
  return strokes.map((stroke) => stroke.map(round));
}

/** SVG path data for a shape, relative to its box; also accepted by `Path2D`. */
export function shapePath(item: ShapeItem): string {
  return shapeStrokes(item)
    .map((s) => {
      let d = `M${s[0]} ${s[1]}`;
      for (let i = 2; i + 5 < s.length; i += 6) d += `C${s[i]} ${s[i + 1]} ${s[i + 2]} ${s[i + 3]} ${s[i + 4]} ${s[i + 5]}`;
      return d;
    })
    .join("");
}
