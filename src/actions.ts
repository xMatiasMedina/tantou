// Application service: every user-level operation (open, save, add pages,
// sign, print...) as one function that coordinates the store, the Rust
// backend and the pdf.js controller. Components only call these.
import { ask } from "@tauri-apps/plugin-dialog";
import { InvalidPDFException } from "pdfjs-dist";
import { backend, errorMessage, fontFile, type EditOp, type FontFile, type PagePosition, type PageRange } from "./backend";
import * as host from "./host";
import { DocumentController, OpenCancelled, type FindStatus, type ViewState } from "./pdf/controller";
import { displayToBase, LINE_HEIGHT } from "./pdf/geometry";
import { SHAPE_RED, type ShapeKind } from "./pdf/shapes";
import { buildEditOps, printDocument, thumbnailDataUrl } from "./pdf/render";
import { isDirty, newId, pendingItems, useStore } from "./store";
import { askPagePosition, askPassword, askSignature, askUnsaved, notify } from "./ui-bridge";

export interface FindResult {
  current: number;
  total: number;
  status: FindStatus;
}

const findListeners = new Set<(result: FindResult) => void>();
export const onFindResult = (listener: (result: FindResult) => void) => {
  findListeners.add(listener);
  return () => void findListeners.delete(listener);
};

let resolveReady: (() => void) | null = null;
/** Runs once when the next document's pages exist, before React draws the overlays. */
let onNextPages: ((count: number) => void) | null = null;

export const controller = new DocumentController({
  pagesInit: (count) => {
    useStore.getState().documentLoaded(count);
    onNextPages?.(count);
    onNextPages = null;
    resolveReady?.();
    resolveReady = null;
  },
  pageChanged: (page) => useStore.getState().setPage(page),
  scaleChanged: (scale) => useStore.getState().setScale(scale),
  rotationChanged: (rotation) => useStore.getState().setRotation(rotation),
  findUpdated: (result) => findListeners.forEach((listener) => listener(result)),
  formsModified: () => useStore.getState().markFormsDirty(),
  passwordNeeded: (retry) => askPassword(retry),
});

const nextFrame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));

/** Loads bytes into the viewer and waits until its pages exist. */
/** The view the next opened document starts with (a tab coming back keeps its zoom and scroll). */
let nextView: ViewState | undefined;

export function setNextView(view: ViewState | undefined): void {
  nextView = view;
}

async function show(bytes: Uint8Array, keepView = false): Promise<void> {
  const ready = new Promise<void>((resolve) => (resolveReady = resolve));
  const start = keepView ? controller.captureView() : nextView;
  nextView = undefined;
  await controller.load(bytes, start);
  await ready;
}

function friendlyOpenError(error: unknown, name: string): string {
  if (error instanceof InvalidPDFException || (error as { name?: string })?.name === "InvalidPDFException") {
    return `Couldn't open "${name}": it isn't a PDF, or it's damaged.`;
  }
  return errorMessage(error);
}

async function withBusy<T>(label: string, job: () => Promise<T>): Promise<T | undefined> {
  useStore.getState().setBusy(label);
  try {
    return await job();
  } catch (error) {
    notify.error(errorMessage(error));
    return undefined;
  } finally {
    useStore.getState().setBusy(null);
  }
}

/** Asks what to do with unsaved changes. Resolves true when it's fine to continue. */
export async function confirmLeave(): Promise<boolean> {
  const s = useStore.getState();
  if (s.view !== "viewer" || !isDirty(s)) return true;
  const choice = await askUnsaved(s.doc?.name ?? "this document");
  if (choice === "cancel") return false;
  if (choice === "save") return save(false);
  return true;
}

/** A document being opened: until it ends, the window and the backend may not agree on the current one. */
let opening: Promise<void> = Promise.resolve();

/** Resolves once no document is in the middle of opening. */
export const documentReady = () => opening;

export async function openPath(path: string, discardChanges = false, quiet = false): Promise<void> {
  if (!discardChanges && !(await confirmLeave())) return;
  const name = path.split(/[\\/]/).pop() ?? path;
  if (!quiet) useStore.getState().setBusy("Opening…");
  let opened = () => {};
  opening = new Promise((resolve) => (opened = resolve));
  try {
    const info = await backend.openDocument(path);
    const bytes = await backend.documentBytes();
    useStore.getState().showViewer(info);
    await nextFrame();
    await show(bytes);
    if (controller.password) await backend.setDocumentPassword(controller.password);
    refreshRecentPreview(info.path);
  } catch (error) {
    await controller.close().catch(() => undefined);
    await backend.closeDocument().catch(() => undefined);
    useStore.getState().showHub();
    if (!(error instanceof OpenCancelled)) notify.error(friendlyOpenError(error, name));
  } finally {
    opened();
    useStore.getState().setBusy(null);
  }
}

/** Drops every change since the last save by reading the file again from disk. */
export async function revertToSaved(): Promise<void> {
  const s = useStore.getState();
  const path = s.doc?.path;
  if (!path) return;
  if (isDirty(s)) {
    const discard = await ask("Undo every change since the last save? This can't be undone.", {
      title: s.doc?.name ?? "Reset to last save",
      kind: "warning",
      okLabel: "Reset",
      cancelLabel: "Cancel",
    });
    if (!discard) return;
  }
  await openPath(path, true);
}

/** Reads the focused document again from disk (changed by another app), keeping the view. */
export async function refreshDocument(): Promise<void> {
  const s = useStore.getState();
  const path = s.doc?.path;
  if (!path || s.busy) return;
  if (isDirty(s)) {
    const discard = await ask("Reload the file from disk? Your unsaved changes will be lost.", {
      title: s.doc?.name ?? "Refresh",
      kind: "warning",
      okLabel: "Reload",
      cancelLabel: "Cancel",
    });
    if (!discard) return;
  }
  setNextView(controller.captureView());
  await openPath(path, true, true);
}

/** Open: the first picked PDF opens (or shows, if a document is open), the rest become tabs. */
export async function openWithDialog(): Promise<void> {
  const [first, ...rest] = await host.pickPdfs();
  if (!first) return;
  await openPath(first);
  const { addTab } = await import("./tabs");
  for (const path of rest) await addTab(path);
}

export async function closeToHub(): Promise<void> {
  if (!(await confirmLeave())) return;
  await controller.close();
  await backend.closeDocument();
  useStore.getState().showHub();
}

/** Writes forms, text and signatures into the backend's working copy, plus any page operations. */
async function commitEdits(pageOps: EditOp[] = []): Promise<boolean> {
  const s = useStore.getState();
  const doc = controller.document;
  if (!doc) return false;
  if (s.formsDirty) await backend.replaceDocumentBytes(await doc.saveDocument());
  const ops = [...(await buildEditOps(doc, pendingItems(s.items))), ...pageOps];
  if (ops.length) await backend.applyEdits(ops);
  return s.formsDirty || ops.length > 0;
}

export async function save(saveAs: boolean): Promise<boolean> {
  const s = useStore.getState();
  if (!s.doc || !controller.document) return false;
  let target: string | undefined;
  if (saveAs) {
    const picked = await host.pickSavePath(s.doc.path);
    if (!picked) return false;
    target = picked;
  } else if (!isDirty(s)) {
    return true;
  }
  const saved = await withBusy("Saving…", async () => {
    await commitEdits();
    const info = await backend.saveDocument(target);
    const bytes = await backend.documentBytes();
    useStore.getState().setDoc(info);
    useStore.getState().resetEdits();
    await show(bytes, true);
    notify.success(`Saved "${info.name}"`);
    refreshRecentPreview(info.path);
    return true;
  });
  return saved === true;
}

/** Applies page operations (rotate/delete) after baking in pending edits. */
async function pageOperation(label: string, ops: EditOp[]): Promise<void> {
  await withBusy(label, async () => {
    await commitEdits(ops);
    const bytes = await backend.documentBytes();
    useStore.getState().resetEdits();
    useStore.getState().markPagesDirty();
    await show(bytes, true);
  });
}

/** Changes annotations saved in the document (a highlight's colour, removing one). */
export const editAnnotations = (label: string, ops: EditOp[]) => pageOperation(label, ops);

/**
 * Changes words already in the PDF (keeping their font and place) as one
 * unsaved change. Unlike the toolbar's actions it throws, so the assistant
 * can tell the user why nothing changed.
 */
export async function replaceText(find: string, replace: string, pageIndex?: number, font?: FontFile): Promise<void> {
  await changeDocument("Replacing text…", [{ kind: "replaceText", pageIndex, find, replace, ...(font ? { font: fontFile(font) } : {}) }]);
}

/** Changes what is already in the PDF as one unsaved change; throws when it can't. */
export async function changeDocument(label: string, ops: EditOp[]): Promise<void> {
  useStore.getState().setBusy(label);
  try {
    await commitEdits(ops);
    const bytes = await backend.documentBytes();
    useStore.getState().resetEdits();
    useStore.getState().markPagesDirty();
    await show(bytes, true);
  } finally {
    useStore.getState().setBusy(null);
  }
}

export const rotatePage = (pageIndex: number, degrees: number) => pageOperation("Rotating page…", [{ kind: "rotate", pageIndex, degrees }]);

export async function deletePage(pageIndex: number): Promise<void> {
  if (useStore.getState().pageCount <= 1) {
    notify.info("A PDF needs at least one page.");
    return;
  }
  await pageOperation("Deleting page…", [{ kind: "deletePage", pageIndex }]);
}

/** Adds the pages of dropped PDFs or images, asking whether they go at the start or the end. */
export async function addPages(paths: string[]): Promise<void> {
  if (!paths.length || !controller.document) return;
  const at = await askPagePosition(paths.map((f) => f.split(/[\\/]/).pop() ?? f));
  if (!at || at === "blank") return;
  await insertFiles(paths, at);
}

/** The Organize pop-up's add choices: picks PDFs or images, then adds their pages at `at`. */
export async function addPagesFromFiles(at: PagePosition): Promise<void> {
  if (!controller.document) return;
  const files = await host.pickFilesToAdd();
  if (files.length) await insertFiles(files, at);
}

async function insertFiles(files: string[], at: PagePosition): Promise<void> {
  const added = await insertPages("Adding pages…", at, () => backend.appendFiles(files, at));
  if (added) notify.success(`Added ${added === 1 ? "1 page" : `${added} pages`} ${describePosition(at)}`);
}

/** Removes pages (0-based indexes) as one unsaved change; at least one page must stay. */
export async function removePages(indexes: number[]): Promise<void> {
  const total = controller.document?.numPages ?? 0;
  const unique = [...new Set(indexes)].filter((i) => i >= 0 && i < total);
  if (!unique.length) return;
  if (unique.length >= total) {
    notify.info("A PDF needs at least one page.");
    return;
  }
  // Highest first, so each index still points at the page it named.
  const ops: EditOp[] = unique.sort((a, b) => b - a).map((pageIndex) => ({ kind: "deletePage", pageIndex }));
  await pageOperation(unique.length === 1 ? "Removing page…" : "Removing pages…", ops);
  notify.success(unique.length === 1 ? "Removed 1 page" : `Removed ${unique.length} pages`);
}

/**
 * Saves each part (1-based, inclusive pages) as its own PDF in a folder the
 * user picks. The open document doesn't change; unsaved edits are included.
 */
export async function splitDocument(parts: PageRange[]): Promise<void> {
  const s = useStore.getState();
  const doc = controller.document;
  if (!s.doc || !doc || parts.length < 2) return;
  const folder = await host.pickFolder("Save the parts in", s.doc.path.replace(/[\\/][^\\/]*$/, ""));
  if (!folder) return;
  if (s.items.length || s.formsDirty) await pageOperation("Preparing…", []);
  const written = await withBusy(`Saving ${parts.length} files…`, () => backend.splitDocument(parts, doc.numPages, folder));
  if (!written) return;
  const folderName = folder.split(/[\\/]/).filter(Boolean).pop() ?? folder;
  notify.success(`Saved ${written.length} files in "${folderName}"`);
}

/** Adds one blank page shaped like the page next to it (the last page by default). */
export async function addBlankPage(at: PagePosition = "end"): Promise<number> {
  if (!controller.document) return 0;
  const added = await insertPages("Adding a blank page…", at, () => backend.addBlankPage(at));
  if (added) notify.success(`Added a blank page ${describePosition(at)}`);
  return added;
}

function describePosition(at: PagePosition): string {
  return typeof at === "object" ? `after page ${at.after}` : `at the ${at}`;
}

/** Runs a page insertion and shows the result; resolves to the number of pages added. */
async function insertPages(label: string, at: PagePosition, run: () => Promise<Uint8Array>): Promise<number> {
  const added = await withBusy(label, async () => {
    const before = controller.document?.numPages ?? 0;
    const s = useStore.getState();
    if (s.formsDirty && controller.document) await backend.replaceDocumentBytes(await controller.document.saveDocument());
    const bytes = await run();
    useStore.setState({ formsDirty: false });
    useStore.getState().markPagesDirty();
    // Pages added in front move every pending text box, signature and drawing down.
    onNextPages = (count) => {
      if (at === "start") useStore.getState().shiftPages(count - before);
      else if (typeof at === "object") useStore.getState().shiftPages(count - before, at.after);
    };
    await show(bytes, true);
    // Jump only once page sizes are final and the restored scroll position has been applied.
    await controller.pagesReady();
    await nextFrame();
    const count = controller.document?.numPages ?? before;
    controller.goToPage(at === "start" ? 1 : typeof at === "object" ? Math.min(at.after, before) + 1 : before + 1);
    return count - before;
  });
  return added ?? 0;
}

/** Size of a page in base space (points, page /Rotate applied, view rotation removed). */
export function pageBaseSize(pageIndex: number): { w: number; h: number } | null {
  const view = controller.pageView(pageIndex);
  if (!view) return null;
  const { width, height, scale } = view.viewport;
  const swapped = useStore.getState().rotation % 180 !== 0;
  const w = width / scale;
  const h = height / scale;
  return swapped ? { w: h, h: w } : { w, h };
}

export function addTextAt(pageIndex: number, x: number, y: number): void {
  const fontSize = 12;
  useStore.getState().addItem({
    id: newId(),
    kind: "text",
    page: pageIndex,
    x,
    y: y - (fontSize * LINE_HEIGHT) / 2,
    text: "",
    fontSize,
    color: "#000000",
  });
}

export async function sign(): Promise<void> {
  const signature = await askSignature();
  if (!signature) return;
  placeImage(signature.src, signature.aspect);
}

/** Picks a PNG or JPEG and places it on the current page as a pending edit. */
export async function insertImage(): Promise<void> {
  const file = await pickImageFile();
  if (!file) return;
  try {
    const { src, aspect } = await imageToPng(file);
    placeImage(src, aspect);
  } catch {
    notify.error(`${file.name} isn't a PNG or JPEG image 短刀 can read.`);
  }
}

function pickImageFile(): Promise<File | null> {
  return new Promise((resolve) => {
    const input = document.createElement("input");
    input.type = "file";
    input.accept = "image/png,image/jpeg";
    input.onchange = () => resolve(input.files?.[0] ?? null);
    input.oncancel = () => resolve(null);
    input.click();
  });
}

/** Decodes the image and re-encodes it as PNG (what the PDF writer embeds), capped at 2400 px a side. */
async function imageToPng(file: File): Promise<{ src: string; aspect: number }> {
  const bitmap = await createImageBitmap(file);
  const fit = Math.min(1, 2400 / Math.max(bitmap.width, bitmap.height));
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round(bitmap.width * fit));
  canvas.height = Math.max(1, Math.round(bitmap.height * fit));
  canvas.getContext("2d")?.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
  bitmap.close();
  return { src: canvas.toDataURL("image/png"), aspect: canvas.width / canvas.height };
}

/** Adds a red shape, centred in the visible part of the current page, and selects it. */
export function insertShape(shape: ShapeKind): void {
  const s = useStore.getState();
  if (!controller.document) return;
  const pageIndex = Math.max(0, s.currentPage - 1);
  const size = pageBaseSize(pageIndex) ?? { w: 612, h: 792 };
  const flat = shape === "line" || shape === "arrow";
  const w = Math.min(160, size.w * 0.4);
  const h = flat ? 0 : shape === "ellipse" ? w * 0.75 : w * 0.6;
  const [cx, cy] = visibleCenter(pageIndex) ?? [size.w / 2, size.h / 2];
  const x = Math.min(Math.max(cx - w / 2, 0), size.w - w);
  const y = Math.min(Math.max(cy - h / 2, 0), size.h - h);
  s.setTool("none");
  s.addItem({ id: newId(), kind: "shape", shape, page: pageIndex, x, y, w, h, color: SHAPE_RED, width: 3 });
}

/** Adds an image item, centred in the visible part of the current page. */
function placeImage(src: string, aspect: number): void {
  const signature = { src, aspect };
  const s = useStore.getState();
  const pageIndex = Math.max(0, s.currentPage - 1);
  const size = pageBaseSize(pageIndex) ?? { w: 612, h: 792 };
  const w = Math.min(170, size.w * 0.4);
  const h = w / signature.aspect;
  // Centre it in the part of the page that is on screen, so it lands where the user is looking.
  const [cx, cy] = visibleCenter(pageIndex) ?? [size.w / 2, size.h / 2];
  const x = Math.min(Math.max(cx - w / 2, 0), size.w - w);
  const y = Math.min(Math.max(cy - h / 2, 0), size.h - h);
  s.setTool("none");
  s.addItem({ id: newId(), kind: "image", page: pageIndex, x, y, w, h, src: signature.src });
}

/** Centre of the on-screen part of a page, in base space. */
function visibleCenter(pageIndex: number): [number, number] | null {
  const part = controller.visiblePart(pageIndex);
  const view = controller.pageView(pageIndex);
  const base = pageBaseSize(pageIndex);
  if (!part || !view || !base) return null;
  const k = view.viewport.scale;
  return displayToBase((part.x + part.w / 2) / k, (part.y + part.h / 2) / k, useStore.getState().rotation, base.w, base.h);
}

export async function print(): Promise<void> {
  const doc = controller.document;
  if (!doc) return;
  await withBusy("Preparing to print…", () =>
    printDocument(
      doc,
      pendingItems(useStore.getState().items),
      (page, total) => useStore.getState().setBusy(`Preparing page ${page} of ${total}…`),
      (controller.pdfViewer as unknown as { optionalContentConfigPromise?: Promise<unknown> | null } | null)?.optionalContentConfigPromise,
    ),
  );
}

export async function revealCurrent(): Promise<void> {
  const doc = useStore.getState().doc;
  if (doc) await backend.revealInFolder(doc.path).catch((error) => notify.error(errorMessage(error)));
}

/** Stores a first-page preview and page count for the hub, off the critical path. */
function refreshRecentPreview(path: string): void {
  window.setTimeout(async () => {
    const doc = controller.document;
    if (!doc || useStore.getState().doc?.path !== path) return;
    try {
      await backend.updateRecent(path, doc.numPages, await thumbnailDataUrl(doc));
    } catch {
      // A missing preview only means the hub shows a plain icon.
    }
  }, 600);
}
