// Unsaved text boxes, signatures and drawings, shown over the pages. Each page gets a
// host element that Tantou owns; pdf.js clears unknown children of its page
// divs whenever it re-renders, so the host is re-attached after those events.
import { Button, Tooltip } from "@fluentui/react-components";
import { Delete16Regular, FontDecrease20Regular, FontIncrease20Regular, ReOrderDotsVertical16Regular } from "@fluentui/react-icons";
import { useEffect, useLayoutEffect, useMemo, useRef, type PointerEvent as ReactPointerEvent } from "react";
import { createPortal } from "react-dom";
import { controller, pageBaseSize } from "../actions";
import { LINE_HEIGHT, overlayTransform } from "../pdf/geometry";
import { cssFont } from "../pdf/render";
import { inkCurves, inkSvgPath } from "../pdf/ink";
import { INK_COLORS } from "../palette";
import { useStore, type ImageItem, type InkItem, type OverlayItem, type TextItem } from "../store";

function Swatches({ item }: { item: TextItem | InkItem }) {
  const updateItem = useStore((s) => s.updateItem);
  return (
    <>
      {INK_COLORS.map(([color, name]) => (
        <Tooltip key={color} content={name} relationship="label">
          <button className={`swatch${item.color === color ? " on" : ""}`} style={{ background: color }} aria-label={name} onClick={() => updateItem(item.id, { color }, true)} />
        </Tooltip>
      ))}
      <span className="item-sep" />
    </>
  );
}

/** Converts a pointer movement on screen into base-space points, undoing zoom and view rotation. */
function toBaseDelta(dx: number, dy: number, k: number, rotation: number): [number, number] {
  const x = dx / k;
  const y = dy / k;
  switch (((rotation % 360) + 360) % 360) {
    case 90:
      return [y, -x];
    case 180:
      return [-x, -y];
    case 270:
      return [-y, x];
    default:
      return [x, y];
  }
}

function useDrag(item: OverlayItem, k: number, apply: (dx: number, dy: number) => Partial<OverlayItem>) {
  const rotation = useStore((s) => s.rotation);
  const updateItem = useStore((s) => s.updateItem);
  return (event: ReactPointerEvent) => {
    if (event.button !== 0) return;
    event.preventDefault();
    event.stopPropagation();
    useStore.getState().select(item.id);
    const target = event.currentTarget as HTMLElement;
    target.setPointerCapture(event.pointerId);
    const startX = event.clientX;
    const startY = event.clientY;
    let recorded = false;
    const move = (e: PointerEvent) => {
      const [dx, dy] = toBaseDelta(e.clientX - startX, e.clientY - startY, k, rotation);
      if (!recorded && Math.hypot(dx, dy) < 0.5) return;
      updateItem(item.id, apply(dx, dy), !recorded);
      recorded = true;
    };
    const up = () => {
      target.removeEventListener("pointermove", move);
      target.removeEventListener("pointerup", up);
      target.removeEventListener("pointercancel", up);
    };
    target.addEventListener("pointermove", move);
    target.addEventListener("pointerup", up);
    target.addEventListener("pointercancel", up);
  };
}

function ItemBar({ item, below }: { item: OverlayItem; below: boolean }) {
  const updateItem = useStore((s) => s.updateItem);
  const removeItem = useStore((s) => s.removeItem);
  const keep = (e: React.MouseEvent | React.PointerEvent) => e.preventDefault(); // keep focus in the text box
  return (
    <div className={`item-bar${below ? " below" : ""}`} onPointerDown={(e) => e.stopPropagation()} onMouseDown={keep}>
      {item.kind === "text" && (
        <>
          <Tooltip content="Smaller text" relationship="label">
            <Button size="small" appearance="subtle" icon={<FontDecrease20Regular />} onClick={() => updateItem(item.id, { fontSize: Math.max(6, item.fontSize - 2) }, true)} />
          </Tooltip>
          <span className="item-size">{item.fontSize}</span>
          <Tooltip content="Larger text" relationship="label">
            <Button size="small" appearance="subtle" icon={<FontIncrease20Regular />} onClick={() => updateItem(item.id, { fontSize: Math.min(96, item.fontSize + 2) }, true)} />
          </Tooltip>
          <span className="item-sep" />
          <Swatches item={item} />
        </>
      )}
      {item.kind === "ink" && <Swatches item={item} />}
      <Tooltip content="Delete (Del)" relationship="label">
        <Button size="small" appearance="subtle" icon={<Delete16Regular />} onClick={() => removeItem(item.id)} />
      </Tooltip>
    </div>
  );
}

function TextBox({ item, k, selected }: { item: TextItem; k: number; selected: boolean }) {
  const ref = useRef<HTMLDivElement>(null);
  const edited = useRef(false);
  const updateItem = useStore((s) => s.updateItem);
  const select = useStore((s) => s.select);
  const startDrag = useDrag(item, k, (dx, dy) => ({ x: item.x + dx, y: item.y + dy }));

  useLayoutEffect(() => {
    const el = ref.current;
    if (el && document.activeElement !== el && el.innerText !== item.text) el.innerText = item.text;
  }, [item.text]);

  useEffect(() => {
    if (!item.text) ref.current?.focus();
    // Only on mount: a fresh box takes the caret.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return (
    <div className={`item text-item${selected ? " selected" : ""}`} style={{ left: item.x * k, top: item.y * k }} onPointerDown={(e) => e.stopPropagation()}>
      <div className="grip" onPointerDown={startDrag} title="Drag to move">
        <ReOrderDotsVertical16Regular />
      </div>
      <div
        ref={ref}
        className="text-content"
        contentEditable="plaintext-only"
        suppressContentEditableWarning
        spellCheck={false}
        role="textbox"
        aria-multiline="true"
        aria-label="Added text"
        style={{ fontSize: item.fontSize * k, color: item.color, ...cssFont(item.font), lineHeight: LINE_HEIGHT }}
        onFocus={() => {
          edited.current = false;
          select(item.id);
        }}
        onInput={(e) => {
          updateItem(item.id, { text: e.currentTarget.innerText }, !edited.current);
          edited.current = true;
        }}
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            e.currentTarget.blur();
            select(null);
          }
        }}
      />
      {selected && <ItemBar item={item} below={item.y * k < 48} />}
    </div>
  );
}

function ImageBox({ item, k, selected }: { item: ImageItem; k: number; selected: boolean }) {
  const startMove = useDrag(item, k, (dx, dy) => ({ x: item.x + dx, y: item.y + dy }));
  const aspect = item.w / item.h;
  // A corner handle resizes towards its corner, keeping the proportions and the opposite corner in place.
  const resizeFrom = (sx: 1 | -1, sy: 1 | -1) => (dx: number, dy: number) => {
    const grow = Math.abs(dx) >= Math.abs(dy * aspect) ? sx * dx : sy * dy * aspect;
    const w = Math.max(16, item.w + grow);
    const h = w / aspect;
    return { w, h, x: sx < 0 ? item.x + item.w - w : item.x, y: sy < 0 ? item.y + item.h - h : item.y };
  };
  const startNw = useDrag(item, k, resizeFrom(-1, -1));
  const startNe = useDrag(item, k, resizeFrom(1, -1));
  const startSw = useDrag(item, k, resizeFrom(-1, 1));
  const startSe = useDrag(item, k, resizeFrom(1, 1));
  return (
    <div
      className={`item image-item${selected ? " selected" : ""}`}
      style={{ left: item.x * k, top: item.y * k, width: item.w * k, height: item.h * k }}
      onPointerDown={startMove}
      tabIndex={0}
      aria-label="Image"
    >
      <img src={item.src} alt="" draggable={false} />
      {selected && (
        <>
          <div className="resize-handle nw" onPointerDown={startNw} title="Drag to resize" />
          <div className="resize-handle ne" onPointerDown={startNe} title="Drag to resize" />
          <div className="resize-handle sw" onPointerDown={startSw} title="Drag to resize" />
          <div className="resize-handle se" onPointerDown={startSe} title="Drag to resize" />
          <ItemBar item={item} below={item.y * k < 48} />
        </>
      )}
    </div>
  );
}

/** A stroke: clicked on its line (not its box) to select it, then dragged as a whole. */
function InkBox({ item, k, selected }: { item: InkItem; k: number; selected: boolean }) {
  const startMove = useDrag(item, k, (dx, dy) => ({ x: item.x + dx, y: item.y + dy }));
  const d = useMemo(() => inkSvgPath(inkCurves(item.points)), [item.points]);
  return (
    <div
      className={`item ink-item${selected ? " selected" : ""}`}
      style={{ left: item.x * k, top: item.y * k, width: item.w * k, height: item.h * k }}
      onPointerDown={selected ? startMove : undefined}
      aria-label="Drawing"
    >
      <svg viewBox={`0 0 ${item.w} ${item.h}`} aria-hidden="true">
        {/* A wider invisible line makes thin strokes easy to pick and to erase. */}
        <path className="ink-hit" data-ink-id={item.id} d={d} strokeWidth={item.width + 12 / k} onPointerDown={startMove} />
        <path className="ink-stroke" d={d} stroke={item.color} strokeWidth={item.width} />
      </svg>
      {selected && <ItemBar item={item} below={item.y * k < 48} />}
    </div>
  );
}

function PageOverlay({ page, items }: { page: number; items: OverlayItem[] }) {
  const version = useStore((s) => s.docVersion);
  const rotation = useStore((s) => s.rotation);
  useStore((s) => s.scale); // re-render on zoom
  const selectedId = useStore((s) => s.selectedId);
  const host = useMemo(() => {
    const el = document.createElement("div");
    el.className = "tantou-overlay";
    return el;
    // A new document means new page divs and a fresh host.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [version, page]);
  // Highlights sit right over the page's image and under its text layer, multiplied over the
  // page so the text stays dark, and never in the way of selecting text.
  const marks = useMemo(() => {
    const el = document.createElement("div");
    el.className = "tantou-overlay tantou-highlights";
    return el;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [version, page]);

  // Layout effect: the host must be in the page before child text boxes try to take focus.
  useLayoutEffect(() => {
    const attach = () => {
      const view = controller.pageView(page);
      if (!view) return;
      if (host.parentElement !== view.div) view.div.append(host);
      const canvas = view.div.querySelector(":scope > .canvasWrapper");
      if (canvas && marks.previousElementSibling !== canvas) canvas.after(marks);
      else if (!canvas && marks.parentElement !== view.div) view.div.prepend(marks);
    };
    attach();
    const bus = controller.eventBus;
    const events = ["pagerendered", "pagerender", "scalechanging", "rotationchanging", "pagesloaded", "textlayerrendered", "annotationlayerrendered"];
    events.forEach((name) => bus.on(name, attach));
    return () => {
      events.forEach((name) => bus.off(name, attach));
      host.remove();
      marks.remove();
    };
  }, [host, marks, page]);

  const view = controller.pageView(page);
  const base = pageBaseSize(page);
  if (!view || !base) return null;
  const k = view.viewport.scale;
  host.style.width = `${base.w * k}px`;
  host.style.height = `${base.h * k}px`;
  host.style.transform = overlayTransform(rotation, base.w * k, base.h * k);
  marks.style.width = host.style.width;
  marks.style.height = host.style.height;
  marks.style.transform = host.style.transform;

  return (
    <>
      {createPortal(
        items.map((item) =>
          item.kind === "highlight"
            ? Array.from({ length: item.rects.length / 4 }, (_, i) => {
                const [x, y, w, h] = item.rects.slice(i * 4, i * 4 + 4);
                return <div key={`${item.id}-${i}`} className="highlight-mark" style={{ left: x * k, top: y * k, width: w * k, height: h * k, background: item.color }} />;
              })
            : null,
        ),
        marks,
      )}
      {createPortal(
        items.map((item) => {
          const selected = selectedId === item.id;
          if (item.kind === "text") return <TextBox key={item.id} item={item} k={k} selected={selected} />;
          if (item.kind === "ink") return <InkBox key={item.id} item={item} k={k} selected={selected} />;
          if (item.kind === "image") return <ImageBox key={item.id} item={item} k={k} selected={selected} />;
          return null;
        }),
        host,
      )}
    </>
  );
}

export function EditLayer() {
  const items = useStore((s) => s.items);
  const version = useStore((s) => s.docVersion);
  const pages = [...new Set(items.map((it) => it.page))];
  return pages.map((page) => <PageOverlay key={`${version}-${page}`} page={page} items={items.filter((it) => it.page === page)} />);
}
