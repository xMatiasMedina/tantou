import { Add16Regular, Folder16Regular, History16Regular } from "@fluentui/react-icons";
import { useRef, useState } from "react";
import { backend, type RecentDocument } from "../backend";
import { folderOf, useFolders } from "../hubFolders";
import { addTab, addTabFromDialog, useTabs } from "../tabs";

interface Suggestion {
  path: string;
  name: string;
}

const samePath = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();
const baseName = (path: string) => path.split(/[\\/]/).pop() ?? path;

/**
 * "+" and, while the pointer is over it, a short list above it of PDFs to open in a new tab:
 * the rest of the focused document's folder (most recently used first, never-opened last),
 * or else the latest documents. Clicking + itself still asks for a file.
 */
export function AddTabButton({ onOpenChange }: { onOpenChange(open: boolean): void }) {
  const [list, setList] = useState<{ title: string; inFolder: boolean; items: Suggestion[] } | null>(null);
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
    const next = folder
      ? {
          title: folder.name,
          inFolder: true,
          items: folder.paths
            .filter((p) => !open(p))
            .sort((x, y) => lastUsed(y) - lastUsed(x))
            .map((p) => ({ path: p, name: recents.find((r) => samePath(r.path, p))?.name ?? baseName(p) })),
        }
      : {
          title: "Recent",
          inFolder: false,
          items: [...recents]
            .sort((x, y) => y.openedAt - x.openedAt)
            .filter((r) => !open(r.path))
            .slice(0, 4)
            .map((r) => ({ path: r.path, name: r.name })),
        };
    setList(next);
    onOpenChange(true);
  };

  const close = () => {
    window.clearTimeout(hide.current);
    hide.current = window.setTimeout(() => {
      setList(null);
      onOpenChange(false);
    }, 180);
  };

  return (
    <div className="tab-add-wrap" onPointerEnter={() => void show()} onPointerLeave={close}>
      {list && list.items.length > 0 && (
        <div className="tab-suggest" role="menu" aria-label={`Open from ${list.title}`}>
          <div className="tab-suggest-title">
            {list.inFolder ? <Folder16Regular /> : <History16Regular />}
            <span>{list.title}</span>
          </div>
          <div className="tab-suggest-list">
            {list.items.map((item) => (
              <button
                key={item.path}
                type="button"
                role="menuitem"
                className="tab-suggest-item"
                title={item.path}
                onClick={() => {
                  setList(null);
                  onOpenChange(false);
                  void addTab(item.path, true);
                }}
              >
                {item.name}
              </button>
            ))}
          </div>
        </div>
      )}
      <button type="button" className="tab-add" aria-label="Open a PDF in a new tab" onClick={() => void addTabFromDialog()}>
        <Add16Regular />
      </button>
    </div>
  );
}
