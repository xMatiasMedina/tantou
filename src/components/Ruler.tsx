// A see-through ruler laid over the document, like the one in Apple's drawing tools.
// Drag it to move it; turn it with its round grips, the mouse wheel or two fingers (it
// snaps to 0°, 45°, 90°…); double-click straightens it. With Draw on, a stroke started
// beside either long edge comes out as a straight line along that edge.
import { Menu, MenuDivider, MenuItem, MenuList, MenuPopover } from "@fluentui/react-components";
import { ArrowRotateClockwise16Regular } from "@fluentui/react-icons";
import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type PointerEvent as ReactPointerEvent } from "react";
import { create } from "zustand";
import { controller } from "../actions";
import { PAPER, useBlueprint } from "../blueprint";
import { useStore } from "../store";

const KEY = "tantou.ruler";
/** Height of the ruler, in CSS pixels. */
const THICKNESS = 76;
/** A stroke that starts this close outside an edge (CSS pixels) follows it. */
const EDGE_REACH = 32;
/** Angles within this many degrees of a multiple of 45° snap to it. */
const SNAP = 2.5;
/** Paper rulers count centimetres. */
const CM_PER_POINT = 2.54 / 72;
/** Where the round grips sit, from the centre (CSS pixels). */
const GRIP_OFFSET = 170;

interface RulerState {
  shown: boolean;
  /** Centre, relative to the document area. */
  cx: number;
  cy: number;
  /** Degrees, clockwise. */
  angle: number;
}

export const useRuler = create<RulerState>(() => ({ shown: localStorage.getItem(KEY) === "1", cx: -1, cy: -1, angle: 0 }));

export function toggleRuler(): void {
  const shown = !useRuler.getState().shown;
  localStorage.setItem(KEY, shown ? "1" : "0");
  useRuler.setState({ shown });
}

/** The element the ruler is laid over, for turning screen points into ruler space. */
let stageEl: HTMLElement | null = null;

const snapAngle = (angle: number) => {
  const a = (((angle % 360) + 540) % 360) - 180;
  const nearest = Math.round(a / 45) * 45;
  return Math.abs(a - nearest) <= SNAP ? nearest : a;
};

/** The ruler's length: long enough to cross the whole document area at any angle. */
const lengthFor = (stage: DOMRect) => Math.round(2 * Math.hypot(stage.width, stage.height));

export interface RulerGuide {
  /** Maps a pointer position (client pixels) onto the edge line. */
  project(x: number, y: number): [number, number];
}

/**
 * When the ruler is out and (x, y) is just outside one of its long edges, the line a
 * stroke there should follow. `inset` keeps the stroke's own width clear of the edge.
 */
export function rulerGuide(x: number, y: number, inset: number): RulerGuide | null {
  const r = useRuler.getState();
  if (!r.shown || !stageEl) return null;
  const stage = stageEl.getBoundingClientRect();
  const cx = stage.left + r.cx;
  const cy = stage.top + r.cy;
  const rad = (r.angle * Math.PI) / 180;
  const dir: [number, number] = [Math.cos(rad), Math.sin(rad)];
  const normal: [number, number] = [-dir[1], dir[0]]; // towards the bottom edge
  const along = (x - cx) * dir[0] + (y - cy) * dir[1];
  const across = (x - cx) * normal[0] + (y - cy) * normal[1];
  const half = THICKNESS / 2;
  if (Math.abs(along) > lengthFor(stage) / 2) return null;
  const side = across >= half - 2 && across <= half + EDGE_REACH ? 1 : across <= -half + 2 && across >= -half - EDGE_REACH ? -1 : 0;
  if (!side) return null;
  const offset = side * (half + inset);
  return {
    project(px, py) {
      const t = (px - cx) * dir[0] + (py - cy) * dir[1];
      return [cx + dir[0] * t + normal[0] * offset, cy + dir[1] * t + normal[1] * offset];
    },
  };
}

/** A 1, 2 or 5 × 10ⁿ step at least `min` long. */
function niceStep(min: number): number {
  const power = 10 ** Math.floor(Math.log10(min));
  for (const m of [1, 2, 5, 10]) if (m * power >= min) return m * power;
  return 10 * power;
}

/** Ticks along both long edges, counted out from the centre in the page's units at the current zoom. */
function drawTicks(canvas: HTMLCanvasElement, length: number, pxPerUnit: number) {
  const dpr = window.devicePixelRatio || 1;
  canvas.width = Math.round(length * dpr);
  canvas.height = Math.round(THICKNESS * dpr);
  const ctx = canvas.getContext("2d");
  if (!ctx) return;
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, length, THICKNESS);
  const major = niceStep(48 / pxPerUnit);
  const majorPx = major * pxPerUnit;
  const minors = majorPx / 10 >= 4 ? 10 : majorPx / 5 >= 4 ? 5 : majorPx / 2 >= 4 ? 2 : 1;
  const minorPx = majorPx / minors;
  const mid = length / 2;
  const count = Math.ceil(mid / minorPx);
  ctx.fillStyle = "rgb(255 255 255 / 0.85)";
  ctx.font = "500 10px 'Segoe UI Variable Text', 'Segoe UI', sans-serif";
  ctx.textAlign = "center";
  for (let i = -count; i <= count; i++) {
    const x = Math.round(mid + i * minorPx) + 0.5;
    const isMajor = i % minors === 0;
    const isHalf = minors % 2 === 0 && i % (minors / 2) === 0;
    const tick = isMajor ? 16 : isHalf ? 11 : 7;
    ctx.fillRect(x - 0.5, 0, 1, tick);
    ctx.fillRect(x - 0.5, THICKNESS - tick, 1, tick);
    if (isMajor && i !== 0) {
      const value = String(Math.round(Math.abs(i / minors) * major * 1e6) / 1e6);
      ctx.textBaseline = "top";
      ctx.fillText(value, x, 18);
      ctx.textBaseline = "bottom";
      ctx.fillText(value, x, THICKNESS - 18);
    }
  }
}

export function Ruler() {
  const { shown, cx, cy, angle } = useRuler();
  const zoom = useStore((s) => s.scale);
  const docVersion = useStore((s) => s.docVersion);
  const scale = useBlueprint((s) => s.scale);
  const unit = scale === PAPER ? "cm" : scale.unit;
  const root = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const lengthRef = useRef(2000);
  /** Pointers on the ruler body: one moves it, two (touch) also turn it. */
  const pointers = useRef(new Map<number, [number, number]>()).current;
  const [menuAt, setMenuAt] = useState<{ x: number; y: number } | null>(null);

  // First shown: across the middle of the document area.
  useLayoutEffect(() => {
    const stage = root.current?.parentElement;
    if (!shown || !stage) return;
    stageEl = stage;
    const r = stage.getBoundingClientRect();
    lengthRef.current = lengthFor(r);
    const s = useRuler.getState();
    if (s.cx < 0 || s.cx > r.width || s.cy < 0 || s.cy > r.height) useRuler.setState({ cx: r.width / 2, cy: r.height / 2 });
    return () => {
      stageEl = null;
    };
  }, [shown]);

  // Ticks follow the zoom and the drawing's scale.
  useEffect(() => {
    const el = canvas.current;
    if (!shown || !el) return;
    const redraw = () => {
      const k = controller.pdfViewer?.currentScale ?? zoom;
      const perPoint = scale === PAPER ? CM_PER_POINT : scale.perPoint;
      if (stageEl) lengthRef.current = lengthFor(stageEl.getBoundingClientRect());
      if (root.current) {
        root.current.style.width = `${lengthRef.current}px`;
        root.current.style.marginLeft = `${-lengthRef.current / 2}px`;
      }
      drawTicks(el, lengthRef.current, k / perPoint);
    };
    redraw();
    window.addEventListener("resize", redraw);
    return () => window.removeEventListener("resize", redraw);
  }, [shown, zoom, scale, docVersion]);

  // The wheel turns it (Shift: 15° at a time); it never scrolls the page while over the ruler.
  useEffect(() => {
    const el = root.current;
    if (!shown || !el) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      const step = e.shiftKey ? 15 : 1;
      const s = useRuler.getState();
      const next = s.angle + Math.sign(e.deltaY || e.deltaX) * step;
      // One notch is one degree exactly: snapping here would pull every step back to 0° or 45°.
      useRuler.setState({ angle: e.shiftKey ? Math.round(next / 15) * 15 : Math.round(next) });
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, [shown]);

  if (!shown) return null;

  const onBodyDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0 || (e.target as Element).closest(".ruler-grip")) return;
    e.preventDefault();
    e.stopPropagation();
    const el = e.currentTarget;
    el.setPointerCapture(e.pointerId);
    pointers.set(e.pointerId, [e.clientX, e.clientY]);
    if (pointers.size > 1) return; // the first pointer's listeners follow every pointer
    let last = new Map(pointers);
    const centre = (pts: [number, number][]) => [pts.reduce((a, p) => a + p[0], 0) / pts.length, pts.reduce((a, p) => a + p[1], 0) / pts.length];
    const move = (ev: PointerEvent) => {
      if (!pointers.has(ev.pointerId)) return;
      pointers.set(ev.pointerId, [ev.clientX, ev.clientY]);
      const s = useRuler.getState();
      const ids = [...pointers.keys()];
      const now = ids.map((id) => pointers.get(id)!);
      const before = ids.map((id) => last.get(id) ?? pointers.get(id)!);
      const [ax, ay] = centre(before);
      const [bx, by] = centre(now);
      let next = s.angle;
      if (now.length >= 2) {
        const a0 = Math.atan2(before[1][1] - before[0][1], before[1][0] - before[0][0]);
        const a1 = Math.atan2(now[1][1] - now[0][1], now[1][0] - now[0][0]);
        next = s.angle + ((a1 - a0) * 180) / Math.PI;
      }
      useRuler.setState({ cx: s.cx + bx - ax, cy: s.cy + by - ay, angle: next });
      last = new Map(pointers);
    };
    const up = (ev: PointerEvent) => {
      pointers.delete(ev.pointerId);
      last = new Map(pointers);
      if (pointers.size) return;
      useRuler.setState((s) => ({ angle: snapAngle(s.angle) }));
      el.removeEventListener("pointermove", move);
      el.removeEventListener("pointerup", up);
      el.removeEventListener("pointercancel", up);
    };
    el.addEventListener("pointermove", move);
    el.addEventListener("pointerup", up);
    el.addEventListener("pointercancel", up);
  };

  // A grip turns the ruler around its centre, following the pointer.
  const onGripDown = (side: 1 | -1) => (e: ReactPointerEvent<HTMLButtonElement>) => {
    if (e.button !== 0 || !stageEl) return;
    e.preventDefault();
    e.stopPropagation();
    const el = e.currentTarget;
    el.setPointerCapture(e.pointerId);
    const move = (ev: PointerEvent) => {
      if (!stageEl) return;
      const stage = stageEl.getBoundingClientRect();
      const s = useRuler.getState();
      const raw = (Math.atan2(ev.clientY - (stage.top + s.cy), ev.clientX - (stage.left + s.cx)) * 180) / Math.PI;
      useRuler.setState({ angle: snapAngle(side === 1 ? raw : raw + 180) });
    };
    const up = () => {
      el.removeEventListener("pointermove", move);
      el.removeEventListener("pointerup", up);
      el.removeEventListener("pointercancel", up);
    };
    el.addEventListener("pointermove", move);
    el.addEventListener("pointerup", up);
    el.addEventListener("pointercancel", up);
  };

  // Keyboard: arrows move it (Shift: 10 px), [ and ] turn it 1° (Shift: 15°), 0 straightens it.
  const onKeyDown = (e: ReactKeyboardEvent) => {
    const s = useRuler.getState();
    const step = e.shiftKey ? 10 : 1;
    const turn = e.shiftKey ? 15 : 1;
    const moves: Record<string, [number, number]> = { ArrowLeft: [-step, 0], ArrowRight: [step, 0], ArrowUp: [0, -step], ArrowDown: [0, step] };
    if (moves[e.key]) useRuler.setState({ cx: s.cx + moves[e.key][0], cy: s.cy + moves[e.key][1] });
    else if (e.key === "[" || e.key === "{") useRuler.setState({ angle: Math.round(s.angle - turn) });
    else if (e.key === "]" || e.key === "}") useRuler.setState({ angle: Math.round(s.angle + turn) });
    else if (e.key === "0") useRuler.setState({ angle: 0 });
    else if (e.key === "Escape" || e.key === "Delete") toggleRuler();
    else return;
    e.preventDefault();
    e.stopPropagation();
  };
  const centre = () => {
    if (!stageEl) return;
    const r = stageEl.getBoundingClientRect();
    useRuler.setState({ cx: r.width / 2, cy: r.height / 2 });
  };

  /** 0° to 90°, the way the angle reads whichever way round the ruler lies. */
  const shownAngle = Math.round(Math.abs(((((angle % 180) + 270) % 180) - 90)));
  return (
    <div
      ref={root}
      className="draw-ruler"
      style={{ transform: `translate(${cx}px, ${cy}px) rotate(${angle}deg)`, width: lengthRef.current, height: THICKNESS, marginLeft: -lengthRef.current / 2, marginTop: -THICKNESS / 2 }}
      onPointerDown={onBodyDown}
      onContextMenu={(e) => {
        e.preventDefault();
        setMenuAt({ x: e.clientX, y: e.clientY });
      }}
      onKeyDown={onKeyDown}
      tabIndex={0}
      onDoubleClick={(e) => {
        if (!(e.target as Element).closest(".ruler-grip")) useRuler.setState({ angle: 0 });
      }}
      role="slider"
      aria-label="Ruler. Drag or arrow keys to move; scroll, the round grips or [ and ] to turn; double-click or 0 to straighten; right-click for exact angles."
      aria-valuenow={shownAngle}
      aria-valuemin={0}
      aria-valuemax={90}
      aria-valuetext={`${shownAngle} degrees`}
    >
      <canvas ref={canvas} className="draw-ruler-ticks" aria-hidden="true" />
      <div className="draw-ruler-angle">
        {shownAngle}°<span>{unit}</span>
      </div>
      {([-1, 1] as const).map((side) => (
        <button key={side} type="button" className="ruler-grip" style={{ left: `calc(50% + ${side * GRIP_OFFSET}px)` }} aria-label="Turn the ruler" title="Drag to turn" onPointerDown={onGripDown(side)}>
          <ArrowRotateClockwise16Regular />
        </button>
      ))}
      <Menu
        open={menuAt !== null}
        onOpenChange={(_, d) => !d.open && setMenuAt(null)}
        positioning={{ target: menuAt ? { getBoundingClientRect: () => DOMRect.fromRect({ x: menuAt.x, y: menuAt.y, width: 0, height: 0 }) } : undefined, position: "below", align: "start" }}
      >
        {/* The menu is portalled, but its events still bubble to the ruler: keep them there. */}
        <MenuPopover onPointerDown={(e) => e.stopPropagation()} onKeyDown={(e) => e.stopPropagation()} onDoubleClick={(e) => e.stopPropagation()}>
          <MenuList>
            {[0, 15, 30, 45, 60, 90, 120, 135, 150].map((a) => (
              <MenuItem key={a} secondaryContent={Math.round(angle) === a ? "Now" : undefined} onClick={() => useRuler.setState({ angle: a })}>
                Turn to {a}°
              </MenuItem>
            ))}
            <MenuDivider />
            <MenuItem onClick={centre}>Centre on screen</MenuItem>
            <MenuItem onClick={toggleRuler}>Hide ruler</MenuItem>
          </MenuList>
        </MenuPopover>
      </Menu>
    </div>
  );
}
