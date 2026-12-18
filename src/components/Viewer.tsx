import { Menu, MenuItem, MenuList, MenuPopover, type PositioningVirtualElement } from "@fluentui/react-components";
import { Copy20Regular, Highlight20Regular, Sparkle20Regular } from "@fluentui/react-icons";
import { useEffect, useRef, useState } from "react";
import { addTextAt, controller, pageBaseSize } from "../actions";
import { beginInk } from "../drawing";
import { openExternal } from "../host";
import { displayToBase } from "../pdf/geometry";
import { askAbout, useAssistant } from "../ai/assistant";
import { hasSelectedText, highlightAt, highlightSelection, type HighlightTarget } from "../highlight";
import { HighlightMenu } from "./HighlightMenu";
import { ShapeMenu } from "./ShapeMenu";
import { MeasureHint } from "./BlueprintMenu";
import { Ruler } from "./Ruler";
import { beginMeasure } from "../blueprint";
import { useStore } from "../store";
import { AssistantPanel } from "./AssistantPanel";
import { DrawBar } from "./DrawBar";
import { EditLayer } from "./EditLayer";
import { SplitStage } from "./SplitStage";
import { TabBar } from "./TabBar";
import { FindBar } from "./FindBar";
import { Thumbnails } from "./Thumbnails";
import { Toolbar } from "./Toolbar";

function pointTarget(x: number, y: number): PositioningVirtualElement {
  return { getBoundingClientRect: () => ({ x, y, left: x, top: y, right: x, bottom: y, width: 0, height: 0 }) };
}

export function Viewer() {
  const view = useStore((s) => s.view);
  const sidebarOpen = useStore((s) => s.sidebarOpen);
  const findOpen = useStore((s) => s.findOpen);
  const tool = useStore((s) => s.tool);
  const docVersion = useStore((s) => s.docVersion);
  const assistantOpen = useAssistant((s) => s.open);
  const containerRef = useRef<HTMLDivElement>(null);
  const viewerRef = useRef<HTMLDivElement>(null);
  const [copyMenu, setCopyMenu] = useState<{ x: number; y: number; text: string; page: number | null; canHighlight: boolean } | null>(null);
  const [highlightMenu, setHighlightMenu] = useState<{ x: number; y: number; target: HighlightTarget } | null>(null);

  useEffect(() => {
    const container = containerRef.current;
    const viewerEl = viewerRef.current;
    if (!container || !viewerEl) return;
    controller.attach(container, viewerEl);

    const onWheel = (e: WheelEvent) => {
      if (!e.ctrlKey && !e.metaKey) return;
      e.preventDefault();
      const delta = e.deltaMode === WheelEvent.DOM_DELTA_LINE ? e.deltaY * 33 : e.deltaY;
      // Touchpad pinches arrive as many small fractional deltas and follow the fingers;
      // a mouse wheel notch (about 100 px) is one 20% step.
      const pinch = Math.abs(delta) < 50 && !Number.isInteger(delta);
      const notches = Math.max(1, Math.round(Math.abs(delta) / 100));
      const factor = pinch ? Math.exp(-delta / 100) : 1.2 ** (-Math.sign(delta) * notches);
      if (factor !== 1) controller.zoomAt(factor, [e.clientX, e.clientY]);
    };
    // Web links open in the default browser; links inside the document stay with pdf.js.
    const onLinkClick = (e: MouseEvent) => {
      const anchor = (e.target as Element | null)?.closest?.("a[href]");
      if (!(anchor instanceof HTMLAnchorElement)) return;
      let url: URL;
      try {
        url = new URL(anchor.href);
      } catch {
        return;
      }
      if (url.origin === location.origin) return;
      e.preventDefault();
      e.stopPropagation();
      if (/^(https?|mailto):$/.test(url.protocol)) void openExternal(url.href);
    };
    container.addEventListener("wheel", onWheel, { passive: false });
    container.addEventListener("click", onLinkClick, true);
    return () => {
      container.removeEventListener("wheel", onWheel);
      container.removeEventListener("click", onLinkClick, true);
    };
  }, []);

  // Keyboard scrolling works as soon as a document shows.
  useEffect(() => {
    if (docVersion && (document.activeElement === document.body || !document.activeElement)) containerRef.current?.focus({ preventScroll: true });
  }, [docVersion]);

  const placeText = (e: React.MouseEvent) => {
    const s = useStore.getState();
    if (s.tool !== "text") return;
    const target = e.target as HTMLElement;
    if (target.closest(".tantou-overlay, input, textarea, select, [contenteditable]")) return;
    const pageEl = target.closest<HTMLElement>(".page[data-page-number]");
    if (!pageEl) return;
    const index = Number(pageEl.dataset.pageNumber) - 1;
    const pageView = controller.pageView(index);
    const base = pageBaseSize(index);
    if (!pageView || !base) return;
    const rect = pageEl.getBoundingClientRect();
    const k = pageView.viewport.scale;
    const [x, y] = displayToBase((e.clientX - rect.left) / k, (e.clientY - rect.top) / k, s.rotation, base.w, base.h);
    addTextAt(index, x, y);
  };

  // Selected text: Copy and Highlight. Otherwise, a highlight under the pointer: its colours.
  const onContextMenu = (e: React.MouseEvent) => {
    const container = containerRef.current;
    if (!container) return;
    if ((e.target as Element).closest(".tantou-overlay .item, input, textarea, [contenteditable]")) return;
    const selection = window.getSelection();
    const text = selection?.toString() ?? "";
    if (text.trim() && container.contains(selection?.anchorNode ?? null)) {
      e.preventDefault();
      const start = selection?.getRangeAt(0).startContainer;
      const startEl = start instanceof Element ? start : start?.parentElement;
      const page = Number(startEl?.closest<HTMLElement>(".page[data-page-number]")?.dataset.pageNumber) || null;
      setCopyMenu({ x: e.clientX, y: e.clientY, text, page, canHighlight: hasSelectedText(container) });
      return;
    }
    const { clientX: x, clientY: y } = e;
    const from = e.target as Element;
    void highlightAt(x, y, from).then((target) => target && setHighlightMenu({ x, y, target }));
  };

  return (
    <div className="viewer-shell" hidden={view !== "viewer"}>
      <Toolbar />
      <div className="viewer-body">
        {sidebarOpen && <Thumbnails />}
        <div className="viewer-stage">
          <SplitStage>
          <div
            ref={containerRef}
            className={`viewer-scroll tool-${tool}`}
            tabIndex={0}
            onPointerDownCapture={(e) => {
              // Drawing takes the pointer before text selection, links or items can.
              if (containerRef.current && (beginInk(e.nativeEvent, containerRef.current) || beginMeasure(e.nativeEvent, containerRef.current))) {
                e.preventDefault();
                e.stopPropagation();
              }
            }}
            onPointerDown={() => {
              if (useStore.getState().selectedId) useStore.getState().select(null);
            }}
            onClick={placeText}
            onContextMenu={onContextMenu}
          >
            <div ref={viewerRef} className="pdfViewer" />
          </div>
          </SplitStage>
          {findOpen && <FindBar />}
          {tool === "text" && <div className="tool-hint">Click on a page to add text. Press Esc when you're done.</div>}
          {(tool === "draw" || tool === "erase") && <DrawBar />}
          <MeasureHint />
          <Ruler />
        </div>
        {assistantOpen && <AssistantPanel />}
      </div>
      <TabBar />
      <EditLayer />
      <Menu open={copyMenu !== null} onOpenChange={(_, d) => !d.open && setCopyMenu(null)} positioning={{ target: copyMenu ? pointTarget(copyMenu.x, copyMenu.y) : undefined, position: "below", align: "start" }}>
        <MenuPopover>
          <MenuList>
            <MenuItem icon={<Copy20Regular />} secondaryContent="Ctrl+C" onClick={() => copyMenu && void navigator.clipboard.writeText(copyMenu.text)}>
              Copy
            </MenuItem>
            {copyMenu?.canHighlight && (
              <MenuItem icon={<Highlight20Regular />} onClick={() => containerRef.current && highlightSelection(containerRef.current)}>
                Highlight
              </MenuItem>
            )}
            <MenuItem icon={<Sparkle20Regular />} onClick={() => copyMenu && askAbout(copyMenu.text, copyMenu.page)}>
              Ask AI
            </MenuItem>
          </MenuList>
        </MenuPopover>
      </Menu>
      <ShapeMenu />
      <HighlightMenu target={highlightMenu?.target ?? null} at={highlightMenu ? pointTarget(highlightMenu.x, highlightMenu.y) : undefined} onClose={() => setHighlightMenu(null)} />
    </div>
  );
}
