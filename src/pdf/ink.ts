// Freehand strokes. Captured pointer positions become one smooth cubic Bézier
// path; the same segments are drawn on screen (SVG), on paper (canvas) and
// into the file (the engine's `ink` op), so all three match.

/** Length of the tiny segment that stands for a tap; with round caps it shows as a dot. */
const DOT_LENGTH = 0.01;

const round = (v: number) => Math.round(v * 100) / 100;

/** Drops points that add no visible detail (Ramer-Douglas-Peucker), keeping both ends. */
export function simplify(points: number[], tolerance: number): number[] {
  const n = points.length / 2;
  if (n <= 2) return points.slice();
  const keep = new Uint8Array(n);
  keep[0] = 1;
  keep[n - 1] = 1;
  const ranges: [number, number][] = [[0, n - 1]];
  for (let range = ranges.pop(); range; range = ranges.pop()) {
    const [first, last] = range;
    const ax = points[first * 2];
    const ay = points[first * 2 + 1];
    const dx = points[last * 2] - ax;
    const dy = points[last * 2 + 1] - ay;
    const length = Math.hypot(dx, dy);
    let worst = -1;
    let worstDistance = tolerance;
    for (let i = first + 1; i < last; i++) {
      const px = points[i * 2] - ax;
      const py = points[i * 2 + 1] - ay;
      const distance = length === 0 ? Math.hypot(px, py) : Math.abs(dx * py - dy * px) / length;
      if (distance > worstDistance) {
        worst = i;
        worstDistance = distance;
      }
    }
    if (worst > 0) {
      keep[worst] = 1;
      ranges.push([first, worst], [worst, last]);
    }
  }
  const out: number[] = [];
  for (let i = 0; i < n; i++) if (keep[i]) out.push(points[i * 2], points[i * 2 + 1]);
  return out;
}

/**
 * The stroke in the engine's format: start point, then cubic segments
 * (x1 y1 x2 y2 x y). The curve passes through the first and last points and
 * through the midpoints between the others, which smooths pointer jitter.
 */
export function inkCurves(points: number[]): number[] {
  const n = points.length / 2;
  if (n === 0) return [];
  const out = [points[0], points[1]];
  if (n === 2) {
    const [x0, y0, x1, y1] = points;
    out.push(x0 + (x1 - x0) / 3, y0 + (y1 - y0) / 3, x0 + (2 * (x1 - x0)) / 3, y0 + (2 * (y1 - y0)) / 3, x1, y1);
  }
  let qx = points[0];
  let qy = points[1];
  for (let i = 1; i < n - 1; i++) {
    const cx = points[i * 2];
    const cy = points[i * 2 + 1];
    const nx = points[i * 2 + 2];
    const ny = points[i * 2 + 3];
    const last = i === n - 2;
    const ex = last ? nx : (cx + nx) / 2;
    const ey = last ? ny : (cy + ny) / 2;
    // The quadratic q → c → e, written as a cubic.
    out.push(qx + (2 / 3) * (cx - qx), qy + (2 / 3) * (cy - qy), ex + (2 / 3) * (cx - ex), ey + (2 / 3) * (cy - ey), ex, ey);
    qx = ex;
    qy = ey;
  }
  return out.map(round);
}

/** SVG path data for [`inkCurves`] output; also accepted by `Path2D`. */
export function inkSvgPath(curves: number[]): string {
  if (curves.length < 2) return "";
  const [x, y] = curves;
  if (curves.length === 2) return `M${x} ${y}L${round(x + DOT_LENGTH)} ${y}`;
  let d = `M${x} ${y}`;
  for (let i = 2; i + 5 < curves.length; i += 6) {
    d += `C${curves[i]} ${curves[i + 1]} ${curves[i + 2]} ${curves[i + 3]} ${curves[i + 4]} ${curves[i + 5]}`;
  }
  return d;
}

/** The box around a stroke (padded for the pen width) and its points relative to that box. */
export function inkBox(points: number[], width: number) {
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (let i = 0; i < points.length; i += 2) {
    minX = Math.min(minX, points[i]);
    maxX = Math.max(maxX, points[i]);
    minY = Math.min(minY, points[i + 1]);
    maxY = Math.max(maxY, points[i + 1]);
  }
  const pad = width / 2 + 2;
  const x = minX - pad;
  const y = minY - pad;
  return {
    x,
    y,
    w: maxX - minX + 2 * pad,
    h: maxY - minY + 2 * pad,
    points: points.map((v, i) => round(v - (i % 2 === 0 ? x : y))),
  };
}
