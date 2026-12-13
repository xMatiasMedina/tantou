import { Add16Regular, Folder16Regular, History16Regular } from "@fluentui/react-icons";
import { useRef, useState } from "react";
import { backend, type RecentDocument } from "../backend";
import { folderOf, useFolders } from "../hubFolders";
import { addTab, addTabFromDialog, useTabs } from "../tabs";

interface Suggestion {
  path: string;
  name: string;
}

interface Section {
  title: string;
  inFolder: boolean;
  items: Suggestion[];
}

/** Lines visible at once; a longer folder list scrolls. */
const ROWS = 4;
/** Most documents of the same folder offered, most recently used first. */
const FOLDER_MAX = 12;

const samePath = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();
const baseName = (path: string) => path.split(/[\\/]/).pop() ?? path;

/**
 * "+" and, while the pointer is over it, a short list above it of PDFs to open in a new tab:
 * the rest of the focused document's folder (up to 12, most recently used first, never-opened last),
 * topped up with recent documents when the folder has fewer than four to offer. Clicking + itself still asks for a file.
 */
export function AddTabButton({ onOpenChange }: { onOpenChange(open: boolean): void }) {
  const [sections, setSections] = useState<Section[] | null>(null);
  const hide = useRef<number | undefined>(undefined);

  const show = async () => {
    window.clearTimeout(hide.current);
    const { tabs, activeId } = useTabs.getState();
    const open = (p: string) => tabs.some((t) => samePath(t.path, p));
    const active = tabs.find((t) => t.id === activeId);
    let recents: RecentDocument[] = [];
    try {
      recents = await backend.listRecent();
    } catch {
      // No recents: the folder list still works from the folder alone.
    }
    const lastUsed = (p: string) => recents.find((r) => samePath(r.path, p))?.openedAt ?? 0;
    const folder = active ? folderOf(useFolders.getState().folders, active.path) : undefined;
    const inFolder: Suggestion[] = (folder?.paths ?? [])
      .filter((p) => !open(p))
      .sort((x, y) => lastUsed(y) - lastUsed(x))
      .slice(0, FOLDER_MAX)
      .map((p) => ({ path: p, name: recents.find((r) => samePath(r.path, p))?.name ?? baseName(p) }));
    // A folder with 4 or more to offer fills the list (and scrolls); with fewer, recent documents
    // make up the rest, so there are always up to 4 lines.
    const recent: Suggestion[] = [...recents]
      .sort((x, y) => y.openedAt - x.openedAt)
      .filter((r) => !open(r.path) && !inFolder.some((f) => samePath(f.path, r.path)))
      .slice(0, Math.max(0, ROWS - inFolder.length))
      .map((r) => ({ path: r.path, name: r.name }));
    const next: Section[] = [];
    if (folder && inFolder.length) next.push({ title: folder.name, inFolder: true, items: inFolder });
    if (recent.length) next.push({ title: "Recent", inFolder: false, items: recent });
    setSections(next);
    onOpenChange(true);
  };

  const close = () => {
    window.clearTimeout(hide.current);
    hide.current = window.setTimeout(() => {
      setSections(null);
      onOpenChange(false);
    }, 180);
  };

  return (
    <div className="tab-add-wrap" onPointerEnter={() => void show()} onPointerLeave={close}>
      {sections && sections.length > 0 && (
        <div className="tab-suggest" role="menu" aria-label="Open in a new tab">
          {sections.map((section) => (
            <div key={section.title + section.inFolder} className="tab-suggest-section">
              <div className="tab-suggest-title">
                {section.inFolder ? <Folder16Regular /> : <History16Regular />}
                <span>{section.title}</span>
              </div>
              <div className="tab-suggest-list">
                {section.items.map((item) => (
                  <button
                    key={item.path}
                    type="button"
                    role="menuitem"
                    className="tab-suggest-item"
                    title={item.path}
                    onClick={() => {
                      setSections(null);
                      onOpenChange(false);
                      void addTab(item.path, true);
                    }}
                  >
                    {item.name}
                  </button>
                ))}
              </div>
            </div>
          ))}
        </div>
      )}
      <button type="button" className="tab-add" aria-label="Open a PDF in a new tab" onClick={() => void addTabFromDialog()}>
        <Add16Regular />
      </button>
    </div>
  );
}
