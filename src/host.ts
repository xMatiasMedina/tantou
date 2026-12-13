// Window, dialog and shell access (Adapter over the Tauri APIs, with browser fallbacks).
import { getCurrentWindow } from "@tauri-apps/api/window";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { open, save } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import { isTauri } from "./backend";

type Unlisten = () => void;

export const OPEN_PENDING_EVENT = "tantou://open-pending";

export async function setTitle(title: string): Promise<void> {
  document.title = title;
  if (isTauri) await getCurrentWindow().setTitle(title);
}

/** Calls `handler` when the user tries to close the window; it decides whether to allow it. */
export async function onCloseRequested(handler: () => Promise<boolean>): Promise<Unlisten> {
  if (!isTauri) return () => {};
  const win = getCurrentWindow();
  return win.onCloseRequested(async (event) => {
    event.preventDefault();
    if (await handler()) await win.destroy();
  });
}

export async function onOpenPending(handler: () => void): Promise<Unlisten> {
  if (!isTauri) return () => {};
  return getCurrentWebviewWindow().listen(OPEN_PENDING_EVENT, handler);
}

/** Drag-and-drop of files from Explorer; x is in CSS pixels from the window's left edge. */
export type DropState = { kind: "over"; x: number } | { kind: "leave" } | { kind: "drop"; paths: string[]; x: number };

export async function onFileDrop(handler: (state: DropState) => void): Promise<Unlisten> {
  if (!isTauri) return () => {};
  return getCurrentWebview().onDragDropEvent((event) => {
    const p = event.payload;
    if (p.type === "leave") {
      handler({ kind: "leave" });
      return;
    }
    const x = p.position.x / (window.devicePixelRatio || 1);
    if (p.type === "drop") handler({ kind: "drop", paths: p.paths, x });
    else handler({ kind: "over", x });
  });
}

const PDF_FILTER = { name: "PDF documents", extensions: ["pdf"] };

export async function pickPdf(): Promise<string | null> {
  return (await pickPdfs())[0] ?? null;
}

/** The PDFs picked in the open dialog (several can be selected), in the dialog's order. */
export async function pickPdfs(): Promise<string[]> {
  if (!isTauri) return ["/qa/sample.pdf"];
  const picked = await open({ multiple: true, directory: false, filters: [PDF_FILTER] });
  if (!picked) return [];
  return Array.isArray(picked) ? picked : [picked];
}

export async function pickFilesToAdd(): Promise<string[]> {
  if (!isTauri) return ["/qa/sample.pdf"];
  const picked = await open({
    multiple: true,
    directory: false,
    title: "Add pages",
    filters: [{ name: "PDFs and images", extensions: ["pdf", "png", "jpg", "jpeg"] }],
  });
  if (!picked) return [];
  return Array.isArray(picked) ? picked : [picked];
}

export async function pickFolder(title: string, defaultPath: string): Promise<string | null> {
  if (!isTauri) return "/qa";
  const picked = await open({ directory: true, multiple: false, title, defaultPath });
  return typeof picked === "string" ? picked : null;
}

export async function pickSavePath(defaultPath: string): Promise<string | null> {
  if (!isTauri) return defaultPath;
  const target = await save({ defaultPath, filters: [PDF_FILTER] });
  if (!target) return null;
  return /\.pdf$/i.test(target) ? target : `${target}.pdf`;
}

export async function openExternal(url: string): Promise<void> {
  if (isTauri) await openUrl(url);
  else window.open(url, "_blank", "noopener");
}

export async function toggleFullscreen(): Promise<void> {
  if (!isTauri) return;
  const win = getCurrentWindow();
  await win.setFullscreen(!(await win.isFullscreen()));
}
