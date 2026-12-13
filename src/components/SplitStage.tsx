import { startPointerDrag } from "../pointerDrag";
import { useState, type ReactNode } from "react";
import { focusTab, swapPanes, useTabs } from "../tabs";
import { SplitPane } from "./SplitPane";


/**
 * Lays out the editable document (`children`, the focused tab) and up to three
 * read-only tabs: 2 side by side, 3 as two on top and one full width below, 4 as a grid.
 * The editable pane is always the first child so its DOM (bound to pdf.js) never remounts;
 * CSS `order` puts it in its place on screen.
 */
export function SplitStage({ children }: { children: ReactNode }) {
  const tabs = useTabs((s) => s.tabs);
  const activeId = useTabs((s) => s.activeId);
  const split = useTabs((s) => s.split);
  const [dropOn, setDropOn] = useState<string | null>(null);
  const panes = split.length > 1 && activeId && split.includes(activeId) ? split : [];
  const count = Math.max(1, panes.length);

  const paneProps = (id: string, index: number) => ({
    style: { order: index },
    className: `split-pane${count === 3 && index === 2 ? " wide" : ""}${id === activeId && count > 1 ? " focused" : ""}${dropOn === id ? " drop" : ""}${count > 1 ? " has-head" : ""}`,
    "data-pane-id": id,
  });

  const head = (id: string) => {
    const tab = tabs.find((t) => t.id === id);
    return (
      <div
        className="split-head"
        title="Drag onto another pane to swap them"
        onPointerDown={(e) => {
          e.stopPropagation();
          startPointerDrag(e, id, "data-pane-id", swapPanes, setDropOn);
        }}
      >
        <span className="split-head-name">{tab?.name}</span>
      </div>
    );
  };

  return (
    <div className="split-grid" data-count={count}>
      <div {...paneProps(activeId ?? "", Math.max(0, panes.indexOf(activeId ?? "")))}>
        {count > 1 && activeId && head(activeId)}
        {children}
      </div>
      {panes
        .filter((id) => id !== activeId)
        .map((id) => {
          const tab = tabs.find((t) => t.id === id);
          if (!tab) return null;
          return (
            <div key={id} {...paneProps(id, panes.indexOf(id))} onPointerDown={() => void focusTab(id)}>
              {head(id)}
              <SplitPane tab={tab} />
            </div>
          );
        })}
    </div>
  );
}
