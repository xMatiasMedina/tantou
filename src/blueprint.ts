// Blueprint tools: the drawing's scale, measurements to that scale, and the PDF's layers.
// Measurements are on-screen only: they never mark the document as changed or go into the file.
import { create } from "zustand";
import { controller, pageBaseSize } from "./actions";
import { displayToBase } from "./pdf/geometry";
import { useStore } from "./store";

export const UNITS = ["mm", "cm", "m", "in", "ft"] as const;
export type Unit = (typeof UNITS)[number];
const MM_PER: Record<Unit, number> = { mm: 1, cm: 10, m: 1000, in: 25.4, ft: 304.8 };
/** One PDF point on paper, in millimetres. */
const MM_PER_POINT = 25.4 / 72;

/** How a distance on the page (in points) maps to the real world. */
export interface Scale {
  /** Real units per PDF point. */
  perPoint: number;
  unit: Unit;
  /** What the user set, shown back to them: "1:100", or "Calibrated". */
  label: string;
}

export const PAPER: Scale = { perPoint: MM_PER_POINT, unit: "mm", label: "1:1" };

export function ratioScale(ratio: number, unit: Unit): Scale {
  return { perPoint: (MM_PER_POINT * ratio) / MM_PER[unit], unit, label: `1:${ratio}` };
}

/** A scale from a line of `points` length that is `real` long in `unit`. */
export function calibratedScale(points: number, real: number, unit: Unit): Scale {
  return { perPoint: real / points, unit, label: "Calibrated" };
}

const scaleKey = (path: string) => `tantou.scale.${path}`;

function storedScale(path: string | undefined): Scale {
  if (!path) return PAPER;
  try {
    const value = JSON.parse(localStorage.getItem(scaleKey(path)) ?? "null") as Scale | null;
    if (value && value.perPoint > 0 && UNITS.includes(value.unit)) return value;
  } catch {
    // A damaged entry means the default.
  }
  return PAPER;
}

export type Measurement = { id: string; page: number; kind: "distance" | "area"; points: number[] };
export type MeasureTool = "distance" | "area" | "calibrate";

interface BlueprintState {
  /** The scale of the document in front, remembered per file. */
  scale: Scale;
  measurements: Measurement[];
  /** A finished calibration line waiting for its real length. */
  calibrating: number | null;
  scaleDialog: boolean;
}

export const useBlueprint = create<BlueprintState>(() => ({ scale: PAPER, measurements: [], calibrating: null, scaleDialog: false }));

// A different document brings its own scale and no measurements.
let shownPath: string | undefined;
useStore.subscribe((s) => {
  const path = s.doc?.path;
  if (path === shownPath) return;
  shownPath = path;
  useBlueprint.setState({ scale: storedScale(path), measurements: [], calibrating: null });
});

export function setScale(scale: Scale): void {
  const path = useStore.getState().doc?.path;
  if (path) {
    if (scale === PAPER || (scale.label === "1:1" && scale.unit === "mm")) localStorage.removeItem(scaleKey(path));
    else localStorage.setItem(scaleKey(path), JSON.stringify(scale));
  }
  useBlueprint.setState({ scale, calibrating: null, scaleDialog: false });
}

export const openScaleDialog = () => useBlueprint.setState({ scaleDialog: true, calibrating: null });
export const clearMeasurements = () => useBlueprint.setState({ measurements: [] });
export const removeMeasurement = (id: string) => useBlueprint.setState((s) => ({ measurements: s.measurements.filter((m) => m.id !== id) }));

/** "12.5 m", with fewer decimals for bigger numbers. */
export function formatLength(points: number, scale: Scale): string {
  return `${round(points * scale.perPoint)} ${scale.unit}`;
}

export function formatArea(squarePoints: number, scale: Scale): string {
  return `${round(squarePoints * scale.perPoint * scale.perPoint)} ${scale.unit}²`;
}

function round(value: number): string {
  const digits = Math.abs(value) >= 100 ? 0 : Math.abs(value) >= 10 ? 1 : 2;
  return value.toLocaleString(undefined, { minimumFractionDigits: 0, maximumFractionDigits: digits });
}

export function pathLength(points: number[], closed = false): number {
  let total = 0;
  const n = points.length / 2;
  for (let i = 1; i < n + (closed ? 1 : 0); i++) {
    const a = (i - 1) % n;
    const b = i % n;
    total += Math.hypot(points[b * 2] - points[a * 2], points[b * 2 + 1] - points[a * 2 + 1]);
  }
  return total;
}

/** Area of a polygon (shoelace formula), in square points. */
export function polygonArea(points: number[]): number {
  const n = points.length / 2;
  let sum = 0;
  for (let i = 0; i < n; i++) {
    const j = (i + 1) % n;
    sum += points[i * 2] * points[j * 2 + 1] - points[j * 2] * points[i * 2 + 1];
  }
  return Math.abs(sum) / 2;
}

// ---- Measuring with the pointer ----

const SVG_NS = "http://www.w3.org/2000/svg";
/** A press that moves less than this (in screen pixels) is a click, not a drag. */
const CLICK_SLOP = 4;
/** Clicking this close to an area's first corner closes it. */
const CLOSE_DISTANCE = 10;

interface Pending {
  tool: MeasureTool;
  page: number;
  pageEl: HTMLElement;
  /** Corners in base space. */
  points: number[];
  preview: SVGSVGElement;
  label: HTMLDivElement;
  /** When and where the last corner was clicked, to notice a double click. */
  last: { at: number; x: number; y: number };
  cleanup(): void;
}

let pending: Pending | null = null;

const toolOf = (tool: string): MeasureTool | null => (tool === "measure" ? "distance" : tool === "area" || tool === "calibrate" ? tool : null);

/** Cancels a measurement in progress (Esc, or another tool). */
export function cancelMeasuring(): boolean {
  if (!pending) return false;
  pending.cleanup();
  pending = null;
  return true;
}
useStore.subscribe((s, before) => {
  if (s.tool !== before.tool || s.docVersion !== before.docVersion) cancelMeasuring();
});

/** Base-space point under the pointer on `pageEl`, kept on the page. */
function pointOn(pageEl: HTMLElement, page: number, clientX: number, clientY: number): [number, number] | null {
  const view = controller.pageView(page);
  const base = pageBaseSize(page);
  if (!view || !base) return null;
  const k = view.viewport.scale;
  const rect = pageEl.getBoundingClientRect();
  const sx = Math.min(Math.max(clientX - rect.left, 0), rect.width);
  const sy = Math.min(Math.max(clientY - rect.top, 0), rect.height);
  return displayToBase(sx / k, sy / k, useStore.getState().rotation, base.w, base.h);
}

/** Screen point (relative to the page box) of a base-space point: the inverse of `pointOn`. */
function screenOf(page: number, x: number, y: number): [number, number] {
  const view = controller.pageView(page);
  const base = pageBaseSize(page);
  if (!view || !base) return [x, y];
  const k = view.viewport.scale;
  switch (((useStore.getState().rotation % 360) + 360) % 360) {
    case 90:
      return [(base.h - y) * k, x * k];
    case 180:
      return [(base.w - x) * k, (base.h - y) * k];
    case 270:
      return [y * k, (base.w - x) * k];
    default:
      return [x * k, y * k];
  }
}

/** Snaps the last point to 0°, 45° or 90° from the one before (Shift). */
function snap(points: number[], [x, y]: [number, number]): [number, number] {
  const n = points.length;
  if (n < 2) return [x, y];
  const [px, py] = [points[n - 2], points[n - 1]];
  const angle = Math.round(Math.atan2(y - py, x - px) / (Math.PI / 4)) * (Math.PI / 4);
  const length = Math.hypot(x - px, y - py);
  return [px + Math.cos(angle) * length, py + Math.sin(angle) * length];
}

function redraw(p: Pending, hover: [number, number] | null) {
  const pts = hover ? [...p.points, ...hover] : p.points;
  const screen: number[] = [];
  for (let i = 0; i < pts.length; i += 2) screen.push(...screenOf(p.page, pts[i], pts[i + 1]));
  const poly = p.preview.firstElementChild as SVGPolylineElement;
  const closed = p.tool === "area" && pts.length >= 6;
  poly.setAttribute("points", (closed ? [...screen, screen[0], screen[1]] : screen).join(" "));
  const scale = useBlueprint.getState().scale;
  let text = "";
  if (p.tool === "area") text = pts.length >= 6 ? `${formatArea(polygonArea(pts), scale)} · ${formatLength(pathLength(pts, true), scale)} around` : "Click each corner";
  else text = pts.length >= 4 ? (p.tool === "calibrate" ? `${round(pathLength(pts))} pt on the page` : formatLength(pathLength(pts), scale)) : "";
  p.label.textContent = text;
  p.label.hidden = !text;
  const n = screen.length;
  if (n >= 2) {
    p.label.style.left = `${screen[n - 2]}px`;
    p.label.style.top = `${screen[n - 1]}px`;
  }
}

function finish(p: Pending) {
  const { tool, page, points } = p;
  cancelMeasuring();
  if (tool === "calibrate") {
    const length = pathLength(points);
    if (length > 1) useBlueprint.setState({ calibrating: length, scaleDialog: true });
    useStore.getState().setTool("none");
    return;
  }
  const minimum = tool === "area" ? polygonArea(points) > 1 : pathLength(points) > 1;
  if (minimum) useBlueprint.setState((s) => ({ measurements: [...s.measurements, { id: crypto.randomUUID(), page, kind: tool, points: points.map((v) => Math.round(v * 100) / 100) }] }));
}

/**
 * Starts or continues a measurement when a measuring tool is on. A distance is a drag,
 * or a click at each end; an area is a click at each corner, closed by clicking the first
 * corner again, double-clicking or pressing Enter. Shift keeps lines at 0°, 45° or 90°.
 */
export function beginMeasure(down: PointerEvent, container: HTMLElement): boolean {
  const tool = toolOf(useStore.getState().tool);
  if (!tool) return false;
  if (down.pointerType === "mouse" && down.button !== 0) return false;
  const pageEl = (down.target as Element | null)?.closest<HTMLElement>(".page[data-page-number]");
  if (pending && (!pageEl || Number(pageEl.dataset.pageNumber) - 1 !== pending.page)) {
    // A click off the page being measured ends an area, or drops an unfinished line.
    if (pending.tool === "area" && pending.points.length >= 6) finish(pending);
    else cancelMeasuring();
    return true;
  }
  if (!pageEl) return false;
  const page = Number(pageEl.dataset.pageNumber) - 1;
  const at = pointOn(pageEl, page, down.clientX, down.clientY);
  if (!at) return false;
  if (useStore.getState().selectedId) useStore.getState().select(null);

  if (pending) {
    const p = pending;
    const point = down.shiftKey ? snap(p.points, at) : at;
    if (p.tool === "area") {
      const [fx, fy] = screenOf(page, p.points[0], p.points[1]);
      const [cx, cy] = screenOf(page, ...point);
      const double = down.timeStamp - p.last.at < 450 && Math.hypot(down.clientX - p.last.x, down.clientY - p.last.y) < CLOSE_DISTANCE;
      p.last = { at: down.timeStamp, x: down.clientX, y: down.clientY };
      if (p.points.length >= 6 && (Math.hypot(fx - cx, fy - cy) < CLOSE_DISTANCE || double)) finish(p);
      else if (!double) {
        p.points.push(...point);
        redraw(p, null);
      }
    } else {
      p.points.push(...point);
      finish(p);
    }
    return true;
  }

  const preview = document.createElementNS(SVG_NS, "svg");
  preview.setAttribute("class", `measure-preview${tool === "calibrate" ? " calibrate" : ""}`);
  preview.append(document.createElementNS(SVG_NS, "polyline"));
  const label = document.createElement("div");
  label.className = "measure-label live";
  label.hidden = true;
  pageEl.append(preview, label);

  const move = (e: PointerEvent) => {
    if (!pending) return;
    const point = pointOn(pending.pageEl, pending.page, e.clientX, e.clientY);
    if (point) redraw(pending, e.shiftKey ? snap(pending.points, point) : point);
  };
  const key = (e: KeyboardEvent) => {
    if (!pending) return;
    if (e.key === "Enter" && pending.tool === "area" && pending.points.length >= 6) {
      e.preventDefault();
      finish(pending);
    } else if (e.key === "Backspace" && pending.points.length > 2) {
      e.preventDefault();
      pending.points.splice(-2);
      redraw(pending, null);
    }
  };
  container.addEventListener("pointermove", move);
  window.addEventListener("keydown", key, true);
  pending = {
    tool,
    page,
    pageEl,
    points: [...at],
    last: { at: down.timeStamp, x: down.clientX, y: down.clientY },
    preview,
    label,
    cleanup() {
      container.removeEventListener("pointermove", move);
      window.removeEventListener("keydown", key, true);
      preview.remove();
      label.remove();
    },
  };
  redraw(pending, null);

  // A line can also be one drag: if the press moves, its release ends the line.
  if (tool !== "area") {
    const p = pending;
    const up = (e: PointerEvent) => {
      if (e.pointerId !== down.pointerId) return;
      container.removeEventListener("pointerup", up);
      if (pending !== p || Math.hypot(e.clientX - down.clientX, e.clientY - down.clientY) < CLICK_SLOP) return;
      const end = pointOn(p.pageEl, p.page, e.clientX, e.clientY);
      if (!end) return;
      p.points.push(...(e.shiftKey ? snap(p.points, end) : end));
      finish(p);
    };
    container.addEventListener("pointerup", up);
  }
  return true;
}

// ---- Layers (optional content) ----

export interface Layer {
  id: string;
  name: string;
  visible: boolean;
}

type LayerConfig = {
  [Symbol.iterator](): IterableIterator<[string, { name: string | null; visible: boolean }]>;
  setVisibility(id: string, visible: boolean): void;
};

async function layerConfig(): Promise<LayerConfig | null> {
  const viewer = controller.pdfViewer as unknown as { optionalContentConfigPromise: Promise<LayerConfig | null> | null } | null;
  if (!viewer?.optionalContentConfigPromise) return null;
  return (await viewer.optionalContentConfigPromise) ?? null;
}

/** The document's layers, in the order the file lists them. */
export async function listLayers(): Promise<Layer[]> {
  const config = await layerConfig();
  if (!config) return [];
  return [...config].map(([id, group], i) => ({ id, name: group.name?.trim() || `Layer ${i + 1}`, visible: group.visible }));
}

/** Shows or hides a layer on screen and in print; the file itself is not changed. */
export async function setLayerVisible(id: string, visible: boolean): Promise<void> {
  const config = await layerConfig();
  const viewer = controller.pdfViewer as unknown as { optionalContentConfigPromise: Promise<LayerConfig> } | null;
  if (!config || !viewer) return;
  config.setVisibility(id, visible);
  viewer.optionalContentConfigPromise = Promise.resolve(config);
}
