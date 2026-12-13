// DocumentController: the one object that talks to pdf.js's viewer
// components (Mediator between the UI/store and PDFViewer, EventBus,
// PDFLinkService and PDFFindController).
import { AnnotationMode, PasswordResponses, type PDFDocumentProxy } from "pdfjs-dist";
import { EventBus, FindState, LinkTarget, PDFFindController, PDFLinkService, PDFViewer } from "pdfjs-dist/web/pdf_viewer.mjs";
import "pdfjs-dist/web/pdf_viewer.css";
import { openPdf } from "./pdfjs";

export type FindStatus = "found" | "notFound" | "wrapped" | "pending";

export interface ControllerEvents {
  pagesInit(pageCount: number): void;
  pageChanged(page: number): void;
  scaleChanged(scale: number): void;
  rotationChanged(rotation: number): void;
  findUpdated(result: { current: number; total: number; status: FindStatus }): void;
  formsModified(): void;
  passwordNeeded(retry: boolean): Promise<string | null>;
}

export interface ViewState {
  scaleValue: string;
  rotation: number;
  scrollTop: number;
  scrollLeft: number;
}

/** Raised when the user dismisses the password prompt. */
export class OpenCancelled extends Error {}

/** pdf.js wants a localisation service; Tantou draws its own UI, so every string falls back. */
class SilentL10n {
  getLanguage() {
    return "en-US";
  }
  getDirection() {
    return "ltr";
  }
  async get(_ids: unknown, _args?: unknown, fallback?: string) {
    return fallback ?? "";
  }
  async translate(_element: unknown) {}
  async translateOnce(_element: unknown) {}
  pause() {}
  resume() {}
  async destroy() {}
}

const FIND_STATUS: Record<number, FindStatus> = {
  [FindState.FOUND]: "found",
  [FindState.NOT_FOUND]: "notFound",
  [FindState.WRAPPED]: "wrapped",
  [FindState.PENDING]: "pending",
};

export class DocumentController {
  readonly eventBus = new EventBus();
  readonly linkService = new PDFLinkService({ eventBus: this.eventBus, externalLinkTarget: LinkTarget.BLANK });
  readonly findController = new PDFFindController({ eventBus: this.eventBus, linkService: this.linkService, updateMatchesCountOnProgress: true });
  private viewer: PDFViewer | null = null;
  private container: HTMLDivElement | null = null;
  private openPassword: string | null = null;
  private doc: PDFDocumentProxy | null = null;
  private pendingView: ViewState | null = null;
  private query = "";

  constructor(private readonly events: ControllerEvents) {
    this.eventBus.on("pagesinit", () => this.onPagesInit());
    this.eventBus.on("pagechanging", (e: { pageNumber: number }) => events.pageChanged(e.pageNumber));
    this.eventBus.on("scalechanging", (e: { scale: number }) => events.scaleChanged(e.scale));
    this.eventBus.on("rotationchanging", (e: { pagesRotation: number }) => events.rotationChanged(e.pagesRotation));
    const report = (e: { state?: number; matchesCount?: { current: number; total: number } }) => {
      const counts = e.matchesCount ?? { current: 0, total: 0 };
      const status = e.state === undefined ? (counts.total ? "found" : "pending") : FIND_STATUS[e.state] ?? "pending";
      events.findUpdated({ current: counts.current, total: counts.total, status });
    };
    this.eventBus.on("updatefindmatchescount", report);
    this.eventBus.on("updatefindcontrolstate", report);
  }

  /** Binds the viewer to its DOM (once per window). */
  attach(container: HTMLDivElement, viewerElement: HTMLDivElement): void {
    if (this.viewer) return;
    this.container = container;
    this.viewer = new PDFViewer({
      container,
      viewer: viewerElement,
      eventBus: this.eventBus,
      linkService: this.linkService,
      findController: this.findController,
      textLayerMode: 1,
      annotationMode: AnnotationMode.ENABLE_FORMS,
      annotationEditorMode: -1, // AnnotationEditorType.DISABLE: Tantou has its own editing layer
      l10n: new SilentL10n() as never,
      enableAutoLinking: true,
      supportsPinchToZoom: true,
    });
    this.linkService.setViewer(this.viewer);
    // A form counts as edited when the user types into or toggles a field. pdf.js's
    // own storage hook can't tell: it also fires while drawing a selected radio
    // button, which would make an untouched form look unsaved.
    const formEdited = (event: Event) => {
      if (event.isTrusted && event.target instanceof Element && event.target.closest(".annotationLayer")) this.events.formsModified();
    };
    container.addEventListener("input", formEdited, true);
    container.addEventListener("change", formEdited, true);
    // Fit-to-window zoom levels follow the window (and the sidebar) as they resize.
    let frame = 0;
    new ResizeObserver(() => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        const viewer = this.viewer;
        if (!viewer?.pdfDocument || !container.clientWidth) return;
        const value = viewer.currentScaleValue;
        if (value === "auto" || value === "page-width" || value === "page-fit") viewer.currentScaleValue = value;
        else viewer.update();
      });
    }).observe(container);
  }

  get document(): PDFDocumentProxy | null {
    return this.doc;
  }

  get pdfViewer(): PDFViewer | null {
    return this.viewer;
  }

  /** Shows `data`. With `keep`, zoom, rotation and scroll position survive (used after edits and saves). */
  async load(data: Uint8Array, keep?: ViewState): Promise<PDFDocumentProxy> {
    // A reload after an edit reuses the password the user already typed.
    let password = keep ? this.openPassword : null;
    const task = openPdf(data, password ?? undefined);
    task.onPassword = (update: (password: string) => void, reason: number) => {
      void this.events.passwordNeeded(reason === PasswordResponses.INCORRECT_PASSWORD).then((answer) => {
        if (answer === null) void task.destroy();
        else {
          password = answer;
          update(answer);
        }
      });
    };
    let doc: PDFDocumentProxy;
    try {
      doc = await task.promise;
    } catch (error) {
      if (task.destroyed) throw new OpenCancelled();
      throw error;
    }
    const previous = this.doc;
    this.doc = doc;
    this.openPassword = password;
    this.pendingView = keep ?? null;
    this.viewer?.setDocument(doc);
    this.linkService.setDocument(doc, null);
    this.findController.setDocument(doc);
    if (previous) void previous.loadingTask.destroy();
    return doc;
  }

  async close(): Promise<void> {
    this.viewer?.setDocument(null as never);
    this.linkService.setDocument(null, null);
    this.findController.setDocument(null as never);
    const doc = this.doc;
    this.doc = null;
    this.openPassword = null;
    if (doc) await doc.loadingTask.destroy();
  }

  /** The password that opened the current document, if it needed one. */
  get password(): string | null {
    return this.openPassword;
  }

  captureView(): ViewState | undefined {
    if (!this.viewer || !this.container) return undefined;
    return {
      scaleValue: this.viewer.currentScaleValue,
      rotation: this.viewer.pagesRotation,
      scrollTop: this.container.scrollTop,
      scrollLeft: this.container.scrollLeft,
    };
  }

  private onPagesInit(): void {
    const viewer = this.viewer;
    if (!viewer) return;
    const keep = this.pendingView;
    this.pendingView = null;
    viewer.currentScaleValue = keep?.scaleValue ?? "auto";
    if (keep) {
      viewer.pagesRotation = keep.rotation;
      requestAnimationFrame(() => {
        if (this.container) {
          this.container.scrollTop = keep.scrollTop;
          this.container.scrollLeft = keep.scrollLeft;
        }
      });
    }
    this.events.pagesInit(viewer.pagesCount);
  }

  goToPage(page: number): void {
    if (!this.viewer) return;
    const clamped = Math.min(Math.max(1, Math.round(page)), this.viewer.pagesCount);
    this.viewer.currentPageNumber = clamped;
  }

  zoom(steps: number): void {
    this.viewer?.updateScale({ steps, drawingDelay: 200 });
  }

  zoomAt(scaleFactor: number, origin: [number, number]): void {
    this.viewer?.updateScale({ scaleFactor, origin, drawingDelay: 300 });
  }

  setScale(value: string): void {
    if (this.viewer) this.viewer.currentScaleValue = value;
  }

  rotate(delta: number): void {
    if (this.viewer) this.viewer.pagesRotation = (this.viewer.pagesRotation + delta + 360) % 360;
  }

  /** Resolves once every page has its real size, so page positions are final. */
  async pagesReady(): Promise<void> {
    await this.viewer?.pagesPromise;
  }

  /** The part of a page that is on screen, in CSS px from the page's top-left corner. */
  visiblePart(index: number): { x: number; y: number; w: number; h: number } | null {
    const view = this.viewer?.getPageView(index);
    if (!view || !this.container) return null;
    const page = view.div.getBoundingClientRect();
    const box = this.container.getBoundingClientRect();
    const left = Math.max(page.left, box.left);
    const right = Math.min(page.right, box.left + this.container.clientWidth);
    const top = Math.max(page.top, box.top);
    const bottom = Math.min(page.bottom, box.top + this.container.clientHeight);
    if (right <= left || bottom <= top) return null;
    return { x: left - page.left, y: top - page.top, w: right - left, h: bottom - top };
  }

  /** Page view (div + current viewport) for a 0-based page index. */
  pageView(index: number): { div: HTMLDivElement; viewport: { width: number; height: number; scale: number; rotation: number } } | null {
    const view = this.viewer?.getPageView(index);
    return view ? { div: view.div, viewport: view.viewport } : null;
  }

  /**
   * Highlight annotations saved in the document under a point of page `index`, given in
   * CSS pixels from the page's top-left corner as shown (zoom and view rotation included).
   */
  async savedHighlightsAt(index: number, x: number, y: number): Promise<{ id: string; color: [number, number, number] | null }[]> {
    const view = this.viewer?.getPageView(index);
    const page = view?.pdfPage;
    if (!view || !page) return [];
    const [px, py] = view.viewport.convertToPdfPoint(x, y);
    const annotations = (await page.getAnnotations({ intent: "display" })) as {
      id: string;
      subtype: string;
      rect: number[];
      quadPoints?: ArrayLike<number> | null;
      color?: ArrayLike<number> | null;
    }[];
    const inside = (xs: number[], ys: number[]) => px >= Math.min(...xs) && px <= Math.max(...xs) && py >= Math.min(...ys) && py <= Math.max(...ys);
    return annotations
      .filter((a) => a.subtype === "Highlight")
      .filter((a) => {
        const q = a.quadPoints ? Array.from(a.quadPoints) : [];
        for (let i = 0; i + 8 <= q.length; i += 8) {
          if (inside([q[i], q[i + 2], q[i + 4], q[i + 6]], [q[i + 1], q[i + 3], q[i + 5], q[i + 7]])) return true;
        }
        return !q.length && inside([a.rect[0], a.rect[2]], [a.rect[1], a.rect[3]]);
      })
      .map((a) => ({ id: a.id, color: a.color && a.color.length >= 3 ? [a.color[0], a.color[1], a.color[2]] : null }));
  }

  find(query: string, findPrevious = false, again = false): void {
    this.query = query;
    this.eventBus.dispatch("find", {
      source: this,
      type: again ? "again" : "",
      query,
      caseSensitive: false,
      entireWord: false,
      highlightAll: true,
      findPrevious,
      matchDiacritics: false,
    });
  }

  findAgain(previous: boolean): void {
    if (this.query) this.find(this.query, previous, true);
  }

  closeFind(): void {
    this.query = "";
    this.eventBus.dispatch("findbarclose", { source: this });
  }
}
