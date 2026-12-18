// Pointer input for the Draw and Erase tools. While the pointer is down a
// stroke is previewed with a throwaway SVG on the page (no React work per
// move); when it lifts the stroke becomes one undoable ink item.
import { controller, pageBaseSize } from "./actions";
import { displayToBase } from "./pdf/geometry";
import { inkBox, simplify } from "./pdf/ink";
import { rulerGuide } from "./components/Ruler";
import { newId, useStore, type Pen } from "./store";

const SVG_NS = "http://www.w3.org/2000/svg";

/** Starts a stroke or an erase gesture; false when the event isn't one. */
export function beginInk(down: PointerEvent, container: HTMLElement): boolean {
  const s = useStore.getState();
  if (s.tool !== "draw" && s.tool !== "erase") return false;
  if (down.pointerType === "mouse" && down.button !== 0) return false;
  const pageEl = (down.target as Element | null)?.closest<HTMLElement>(".page[data-page-number]");
  if (!pageEl) return false;
  if (s.selectedId) s.select(null);
  if (s.tool === "erase") erase(down, container);
  else draw(down, pageEl, container);
  return true;
}

/** Calls `onSample` for every pointer position until `down`'s pointer lifts, then `onEnd`. */
function track(down: PointerEvent, container: HTMLElement, onSample: (x: number, y: number) => void, onEnd: () => void) {
  container.setPointerCapture(down.pointerId);
  onSample(down.clientX, down.clientY);
  const move = (e: PointerEvent) => {
    if (e.pointerId !== down.pointerId) return;
    const samples = e.getCoalescedEvents?.() ?? [];
    for (const sample of samples.length ? samples : [e]) onSample(sample.clientX, sample.clientY);
  };
  const end = (e: PointerEvent) => {
    if (e.pointerId !== down.pointerId) return;
    container.removeEventListener("pointermove", move);
    container.removeEventListener("pointerup", end);
    container.removeEventListener("pointercancel", end);
    onEnd();
  };
  container.addEventListener("pointermove", move);
  container.addEventListener("pointerup", end);
  container.addEventListener("pointercancel", end);
}

function draw(down: PointerEvent, pageEl: HTMLElement, container: HTMLElement) {
  const index = Number(pageEl.dataset.pageNumber) - 1;
  const view = controller.pageView(index);
  const base = pageBaseSize(index);
  if (!view || !base) return;
  const k = view.viewport.scale;
  const { rotation, pen } = useStore.getState();

  const preview = document.createElementNS(SVG_NS, "svg");
  preview.setAttribute("class", "ink-preview");
  const path = document.createElementNS(SVG_NS, "path");
  path.setAttribute("stroke", pen.color);
  path.setAttribute("stroke-width", String(pen.width * k));
  preview.append(path);
  pageEl.append(preview);

  const points: number[] = [];
  let d = "";
  // Started beside the ruler: the stroke becomes a straight line along its edge, as long
  // as the stretch of edge the pointer has covered.
  const guide = rulerGuide(down.clientX, down.clientY, (pen.width * k) / 2);
  let span: [[number, number], [number, number]] | null = null;
  const toPage = (clientX: number, clientY: number) => {
    const rect = pageEl.getBoundingClientRect();
    const sx = Math.min(Math.max(clientX - rect.left, 0), rect.width);
    const sy = Math.min(Math.max(clientY - rect.top, 0), rect.height);
    return { sx, sy, at: displayToBase(sx / k, sy / k, rotation, base.w, base.h) };
  };
  track(
    down,
    container,
    (clientX, clientY) => {
      if (guide) {
        const [gx, gy] = guide.project(clientX, clientY);
        if (!span) span = [[gx, gy], [gx, gy]];
        else {
          // Keep the two points furthest apart along the edge.
          const [a, b] = span;
          const ab = Math.hypot(b[0] - a[0], b[1] - a[1]);
          if (Math.hypot(gx - a[0], gy - a[1]) > ab) span = [a, [gx, gy]];
          else if (Math.hypot(gx - b[0], gy - b[1]) > ab) span = [[gx, gy], b];
        }
        const ends = span.map(([x, y]) => toPage(x, y));
        points.splice(0, points.length, ...ends[0].at, ...ends[1].at);
        path.setAttribute("d", `M${ends[0].sx.toFixed(1)} ${ends[0].sy.toFixed(1)}L${ends[1].sx.toFixed(1)} ${ends[1].sy.toFixed(1)}l0.01 0`);
        return;
      }
      const rect = pageEl.getBoundingClientRect();
      const sx = Math.min(Math.max(clientX - rect.left, 0), rect.width);
      const sy = Math.min(Math.max(clientY - rect.top, 0), rect.height);
      const [x, y] = displayToBase(sx / k, sy / k, rotation, base.w, base.h);
      const n = points.length;
      // Closer than a screen pixel to the last point adds nothing but noise.
      if (n && Math.hypot(x - points[n - 2], y - points[n - 1]) < 1 / k) return;
      points.push(x, y);
      d += `${d ? "L" : "M"}${sx.toFixed(1)} ${sy.toFixed(1)}`;
      path.setAttribute("d", points.length === 2 ? `${d}l0.01 0` : d);
    },
    () => {
      preview.remove();
      commitStroke(index, points, pen, k);
    },
  );
}

function commitStroke(page: number, raw: number[], pen: Pen, k: number) {
  if (!raw.length) return;
  const box = inkBox(simplify(raw, 0.4 / k), pen.width);
  useStore.getState().addItem({ id: newId(), kind: "ink", page, color: pen.color, width: pen.width, ...box }, false);
}

/** Screen pixels between eraser hit tests along the pointer's path. */
const ERASE_STEP = 3;

/** Removes every stroke the pointer passes over; the whole gesture is one undo step. */
function erase(down: PointerEvent, container: HTMLElement) {
  let recorded = false;
  let last: [number, number] | null = null;
  const eraseAt = (x: number, y: number) => {
    for (const el of document.elementsFromPoint(x, y)) {
      const id = el instanceof SVGElement && el.classList.contains("ink-hit") ? el.dataset.inkId : undefined;
      if (!id) continue;
      useStore.getState().removeItem(id, !recorded);
      recorded = true;
    }
  };
  track(
    down,
    container,
    (clientX, clientY) => {
      // Pointer samples can be far apart on a quick swipe: test the whole path between them.
      const [fromX, fromY] = last ?? [clientX, clientY];
      const steps = Math.max(1, Math.ceil(Math.hypot(clientX - fromX, clientY - fromY) / ERASE_STEP));
      for (let i = 1; i <= steps; i++) eraseAt(fromX + ((clientX - fromX) * i) / steps, fromY + ((clientY - fromY) * i) / steps);
      last = [clientX, clientY];
    },
    () => undefined,
  );
}
