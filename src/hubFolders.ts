// Folders on the home screen: named groups of PDFs, kept in this window's
// local storage so they survive restarts. A PDF lives in at most one folder.
import { create } from "zustand";
import { newId } from "./store";

export interface HubFolder {
  id: string;
  name: string;
  paths: string[];
}

const STORAGE_KEY = "tantou.hubFolders";

function load(): HubFolder[] {
  try {
    const parsed: unknown = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "[]");
    if (!Array.isArray(parsed)) return [];
    return parsed.filter(
      (f): f is HubFolder =>
        typeof f?.id === "string" && typeof f?.name === "string" && Array.isArray(f?.paths) && f.paths.every((p: unknown) => typeof p === "string"),
    );
  } catch {
    return [];
  }
}

const samePath = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();

interface FolderState {
  folders: HubFolder[];
  create(name: string): string;
  rename(id: string, name: string): void;
  remove(id: string): void;
  /** Moves `paths` into folder `id`, or out of every folder when `id` is null. */
  move(paths: string[], id: string | null): void;
}

export const useFolders = create<FolderState>()((set, get) => {
  const commit = (folders: HubFolder[]) => {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(folders));
    set({ folders });
  };
  return {
    folders: load(),
    create(name) {
      const id = newId();
      commit([...get().folders, { id, name: name.trim() || "New folder", paths: [] }]);
      return id;
    },
    rename(id, name) {
      const clean = name.trim();
      if (!clean) return;
      commit(get().folders.map((f) => (f.id === id ? { ...f, name: clean } : f)));
    },
    remove(id) {
      commit(get().folders.filter((f) => f.id !== id));
    },
    move(paths, id) {
      const out = (f: HubFolder) => f.paths.filter((p) => !paths.some((q) => samePath(p, q)));
      commit(get().folders.map((f) => (f.id === id ? { ...f, paths: [...out(f), ...paths] } : { ...f, paths: out(f) })));
    },
  };
});

export function folderOf(folders: HubFolder[], path: string): HubFolder | undefined {
  return folders.find((f) => f.paths.some((p) => samePath(p, path)));
}

/** Where a dragged PDF can land: a folder's id, "recent" (out of folders), or nothing. */
export type DropTarget = string | null;

/**
 * Pointer-based dragging. Tauri takes over the window's native drag-and-drop
 * (files from Explorer), which on Windows switches off HTML5 drag-and-drop, so
 * tiles are dragged with pointer events and drop targets carry `data-drop`.
 */
export function startTileDrag(event: React.PointerEvent, label: string, onDrop: (target: DropTarget) => void): void {
  if (event.button !== 0) return;
  const startX = event.clientX;
  const startY = event.clientY;
  let ghost: HTMLDivElement | null = null;
  let over: HTMLElement | null = null;
  // Windows' own drag (of the thumbnail or selected text) would swallow the pointer
  // events and leave the drag stuck, so it never starts while a tile is held.
  const noNativeDrag = (d: DragEvent) => d.preventDefault();
  window.addEventListener("dragstart", noNativeDrag, true);
  window.getSelection()?.removeAllRanges();

  const targetAt = (x: number, y: number): HTMLElement | null => {
    const hit = document.elementFromPoint(x, y);
    return hit instanceof HTMLElement ? hit.closest<HTMLElement>("[data-drop]") : null;
  };
  const move = (e: PointerEvent) => {
    if (!ghost) {
      if (Math.hypot(e.clientX - startX, e.clientY - startY) < 6) return;
      ghost = document.createElement("div");
      ghost.className = "tile-drag-ghost";
      ghost.textContent = label;
      document.body.appendChild(ghost);
      document.body.classList.add("tile-dragging");
    }
    ghost.style.transform = `translate(${e.clientX + 12}px, ${e.clientY + 12}px)`;
    const next = targetAt(e.clientX, e.clientY);
    if (next !== over) {
      over?.classList.remove("drop-over");
      next?.classList.add("drop-over");
      over = next;
    }
  };
  const end = (e: PointerEvent) => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", end);
    window.removeEventListener("pointercancel", end);
    window.removeEventListener("dragstart", noNativeDrag, true);
    if (!ghost) return;
    ghost.remove();
    document.body.classList.remove("tile-dragging");
    over?.classList.remove("drop-over");
    // The click that follows a drag must not open the PDF.
    const swallow = (c: MouseEvent) => c.stopPropagation();
    window.addEventListener("click", swallow, { capture: true, once: true });
    setTimeout(() => window.removeEventListener("click", swallow, { capture: true }), 80);
    const target = e.type === "pointerup" ? targetAt(e.clientX, e.clientY) : null;
    if (target) onDrop(target.dataset.drop === "recent" ? null : (target.dataset.drop ?? null));
  };
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", end);
  window.addEventListener("pointercancel", end);
}
