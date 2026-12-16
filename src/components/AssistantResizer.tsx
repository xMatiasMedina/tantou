// The assistant panel's width: drag its left edge (or use the arrow keys on it);
// a double click goes back to the usual width. Remembered for every window.
import { useEffect, useLayoutEffect, useState, type PointerEvent } from "react";

const KEY = "tantou.assistantWidth";
const USUAL = 368;
const MIN = 280;
/** Room always left for the document. */
const DOCUMENT_ROOM = 320;

const clamp = (width: number) => Math.round(Math.max(MIN, Math.min(width, window.innerWidth - DOCUMENT_ROOM)));

function saved(): number {
  const width = Number(localStorage.getItem(KEY));
  return Number.isFinite(width) && width >= MIN ? width : USUAL;
}

/** The width to show, and the handle that changes it. */
export function useAssistantWidth() {
  const [wanted, setWanted] = useState(saved);
  const [, rerender] = useState(0);
  // A narrower window squeezes the panel; the chosen width comes back when there is room.
  useEffect(() => {
    const onResize = () => rerender((n) => n + 1);
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);
  const width = clamp(wanted);
  // The tabs along the bottom stay clear of the panel.
  useLayoutEffect(() => {
    const root = document.documentElement.style;
    root.setProperty("--assistant-room", `${width}px`);
    return () => void root.removeProperty("--assistant-room");
  }, [width]);

  const set = (next: number) => {
    const value = clamp(next);
    setWanted(value);
    localStorage.setItem(KEY, String(value));
  };

  const onPointerDown = (e: PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const handle = e.currentTarget;
    handle.setPointerCapture(e.pointerId);
    const right = e.clientX + width;
    const move = (ev: globalThis.PointerEvent) => setWanted(clamp(right - ev.clientX));
    const end = (ev: globalThis.PointerEvent) => {
      handle.removeEventListener("pointermove", move);
      handle.removeEventListener("pointerup", end);
      handle.removeEventListener("pointercancel", end);
      if (ev.type === "pointerup") set(right - ev.clientX);
    };
    handle.addEventListener("pointermove", move);
    handle.addEventListener("pointerup", end);
    handle.addEventListener("pointercancel", end);
  };

  const handle = (
    <div
      className="assistant-resizer"
      role="separator"
      aria-orientation="vertical"
      aria-label="Assistant width"
      aria-valuenow={width}
      aria-valuemin={MIN}
      aria-valuemax={Math.max(MIN, window.innerWidth - DOCUMENT_ROOM)}
      tabIndex={0}
      onPointerDown={onPointerDown}
      onDoubleClick={() => set(USUAL)}
      onKeyDown={(e) => {
        const step = e.key === "ArrowLeft" ? 24 : e.key === "ArrowRight" ? -24 : 0;
        if (!step) return;
        e.preventDefault();
        e.stopPropagation();
        set(width + step);
      }}
    />
  );
  return { width, handle };
}
