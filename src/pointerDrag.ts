// Drag and drop with pointer events. Tauri takes over the window's drag events for
// file drops on Windows, so the browser's own drag and drop never fires for elements.

/** Starts tracking a drag of `id`; on release over an element carrying `attr`, calls `onDrop`. */
export function startPointerDrag(
  e: { button: number; clientX: number; clientY: number },
  id: string,
  attr: string,
  onDrop: (from: string, to: string) => void,
  onHover: (to: string | null) => void,
): void {
  if (e.button !== 0) return;
  const sx = e.clientX;
  const sy = e.clientY;
  let dragging = false;
  const noNativeDrag = (d: DragEvent) => d.preventDefault();
  window.addEventListener("dragstart", noNativeDrag, true);
  const over = (x: number, y: number) =>
    (document.elementFromPoint(x, y)?.closest(`[${attr}]`) as HTMLElement | null)?.getAttribute(attr) ?? null;
  const move = (ev: PointerEvent) => {
    if (!dragging && Math.hypot(ev.clientX - sx, ev.clientY - sy) > 5) {
      dragging = true;
      document.body.classList.add("pointer-dragging");
    }
    if (dragging) onHover(over(ev.clientX, ev.clientY));
  };
  const up = (ev: PointerEvent) => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", up);
    window.removeEventListener("pointercancel", up);
    window.removeEventListener("dragstart", noNativeDrag, true);
    document.body.classList.remove("pointer-dragging");
    onHover(null);
    if (!dragging) return;
    // The click that ends a drag must not also select what it ends on.
    const stop = (c: Event) => {
      c.stopPropagation();
      c.preventDefault();
    };
    window.addEventListener("click", stop, { capture: true, once: true });
    setTimeout(() => window.removeEventListener("click", stop, { capture: true }), 80);
    const to = over(ev.clientX, ev.clientY);
    if (to && to !== id) onDrop(id, to);
  };
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", up);
  window.addEventListener("pointercancel", up);
}
