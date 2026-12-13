import { AnnotationMode, type PDFDocumentProxy } from "pdfjs-dist";
import { EventBus, PDFLinkService, PDFViewer } from "pdfjs-dist/web/pdf_viewer.mjs";
import { useEffect, useRef, useState } from "react";
import { backend, errorMessage } from "../backend";
import { openPdf } from "../pdf/pdfjs";
import type { Tab } from "../tabs";
import { recallView, rememberView } from "../viewMemory";

/** A read-only view of a tab in split view: scrolls and zooms on its own; a click focuses it. */
export function SplitPane({ tab }: { tab: Tab }) {
  const containerRef = useRef<HTMLDivElement>(null);
  const viewerRef = useRef<HTMLDivElement>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const container = containerRef.current;
    const viewerEl = viewerRef.current;
    if (!container || !viewerEl) return;
    let disposed = false;
    let doc: PDFDocumentProxy | null = null;
    const eventBus = new EventBus();
    const linkService = new PDFLinkService({ eventBus });
    const viewer = new PDFViewer({ container, viewer: viewerEl, eventBus, linkService, textLayerMode: 1, annotationMode: AnnotationMode.ENABLE, annotationEditorMode: -1 });
    linkService.setViewer(viewer);
    const capture = () =>
      viewer.pdfDocument &&
      rememberView(tab.path, {
        scaleValue: String(viewer.currentScaleValue),
        rotation: viewer.pagesRotation,
        scrollTop: container.scrollTop,
        scrollLeft: container.scrollLeft,
      });
    eventBus.on("pagesinit", () => {
      const saved = recallView(tab.path);
      viewer.currentScaleValue = saved?.scaleValue ?? "page-width";
      if (saved) {
        viewer.pagesRotation = saved.rotation;
        requestAnimationFrame(() => {
          container.scrollTop = saved.scrollTop;
          container.scrollLeft = saved.scrollLeft;
        });
      }
      eventBus.on("scalechanging", capture);
      container.addEventListener("scroll", capture, { passive: true });
    });
    const resize = new ResizeObserver(() => {
      if (viewer.pdfDocument && container.clientWidth) viewer.currentScaleValue = viewer.currentScaleValue || "page-width";
    });
    resize.observe(container);
    const onWheel = (e: WheelEvent) => {
      if (!e.ctrlKey) return;
      e.preventDefault();
      viewer.currentScale = Math.min(8, Math.max(0.25, viewer.currentScale * (e.deltaY < 0 ? 1.1 : 1 / 1.1)));
    };
    container.addEventListener("wheel", onWheel, { passive: false });
    void backend
      .readPdfFile(tab.path)
      .then((data) => openPdf(data).promise)
      .then((loaded) => {
        if (disposed) return void loaded.loadingTask.destroy();
        doc = loaded;
        viewer.setDocument(loaded);
        linkService.setDocument(loaded, null);
      })
      .catch((e) => !disposed && setError(errorMessage(e)));
    return () => {
      disposed = true;
      container.removeEventListener("scroll", capture);
      resize.disconnect();
      container.removeEventListener("wheel", onWheel);
      viewer.setDocument(null as never);
      void doc?.loadingTask.destroy();
    };
  }, [tab.path]);

  return (
    <div ref={containerRef} className="viewer-scroll split-readonly" tabIndex={-1}>
      <div ref={viewerRef} className="pdfViewer" />
      {error && <p className="split-error">{error}</p>}
    </div>
  );
}
