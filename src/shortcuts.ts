// Window-wide keyboard shortcuts (Acrobat/Edge conventions where they exist).
import { cancelMeasuring } from "./blueprint";
import { useEffect } from "react";
import { closeToHub, controller, openWithDialog, print, save } from "./actions";
import { FOCUS_FIND_EVENT } from "./components/FindBar";
import { toggleFullscreen } from "./host";
import { useStore } from "./store";
import { toggleAssistant } from "./ai/assistant";

const NUDGE = 1;
const NUDGE_FAST = 10;

function isEditable(target: EventTarget | null): boolean {
  return target instanceof HTMLElement && target.closest("input, textarea, select, [contenteditable]:not([contenteditable='false'])") !== null;
}

export function useShortcuts(): void {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const mod = e.ctrlKey || e.metaKey;
      const key = e.key.toLowerCase();

      // Browser keys that would reload the window or navigate away from the app.
      if (e.key === "F5" || e.key === "F7" || e.key === "BrowserBack" || e.key === "BrowserForward" || (mod && (key === "r" || key === "j" || key === "u" || key === "g" || key === "h")) || (e.altKey && (e.key === "ArrowLeft" || e.key === "ArrowRight"))) {
        e.preventDefault();
        return;
      }
      if (e.key === "F11") {
        e.preventDefault();
        void toggleFullscreen();
        return;
      }
      // A dialog owns the keyboard while it is open.
      if (document.querySelector(".fui-DialogSurface")) return;
      const s = useStore.getState();
      if (mod && key === "o") {
        e.preventDefault();
        void openWithDialog();
        return;
      }
      if (s.view !== "viewer") {
        if (mod && (key === "s" || key === "p" || key === "f")) e.preventDefault();
        return;
      }
      if (mod) {
        let handled = true;
        if (key === "s") void save(e.shiftKey);
        else if (key === "p") void print();
        else if (key === "f") {
          s.setFindOpen(true);
          window.dispatchEvent(new Event(FOCUS_FIND_EVENT));
        } else if (key === "w") void closeToHub();
        // Opens and closes the AI assistant, also while typing in it.
        else if (key === "b") toggleAssistant();
        else if (key === "=" || key === "+") controller.zoom(1);
        else if (key === "-") controller.zoom(-1);
        else if (key === "0") controller.setScale("page-fit");
        else if (key === "1") controller.setScale("1");
        else if (key === "2") controller.setScale("page-width");
        else handled = false;
        if (handled) {
          e.preventDefault();
          return;
        }
      }

      if (isEditable(e.target)) return;

      if (mod && key === "z" && !e.shiftKey) {
        e.preventDefault();
        s.undo();
      } else if (mod && (key === "y" || (key === "z" && e.shiftKey))) {
        e.preventDefault();
        s.redo();
      } else if (e.key === "Escape") {
        if (s.findOpen) s.setFindOpen(false);
        else if (cancelMeasuring()) return;
        else if (s.selectedId) s.select(null);
        else if (s.tool !== "none") s.setTool("none");
      } else if (s.selectedId && (e.key === "Delete" || e.key === "Backspace")) {
        e.preventDefault();
        s.removeItem(s.selectedId);
      } else if (s.selectedId && e.key.startsWith("Arrow")) {
        const item = s.items.find((it) => it.id === s.selectedId);
        if (!item) return;
        e.preventDefault();
        const step = e.shiftKey ? NUDGE_FAST : NUDGE;
        const dx = e.key === "ArrowLeft" ? -step : e.key === "ArrowRight" ? step : 0;
        const dy = e.key === "ArrowUp" ? -step : e.key === "ArrowDown" ? step : 0;
        s.updateItem(item.id, { x: item.x + dx, y: item.y + dy }, !e.repeat);
      } else if (!mod && e.key === "Home" && !(e.target instanceof HTMLElement && e.target.closest(".viewer-scroll"))) {
        controller.goToPage(1);
      } else if (!mod && e.key === "End" && !(e.target instanceof HTMLElement && e.target.closest(".viewer-scroll"))) {
        controller.goToPage(s.pageCount);
      }
    };
    // Only editable fields get the browser's context menu (spelling, paste...).
    const onContextMenu = (e: MouseEvent) => {
      if (!e.defaultPrevented && !isEditable(e.target)) e.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("contextmenu", onContextMenu);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("contextmenu", onContextMenu);
    };
  }, []);
}
