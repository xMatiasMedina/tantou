import { startPointerDrag } from "../pointerDrag";
import { Menu, MenuItem, MenuList, MenuPopover, MenuTrigger, Tooltip, type PositioningVirtualElement } from "@fluentui/react-components";
import { Checkmark20Regular, Dismiss12Regular, Dismiss20Regular, Folder20Regular, FolderAdd20Regular, Pin20Regular, PinOff20Regular, SplitVertical20Regular } from "@fluentui/react-icons";
import { useCallback, useEffect, useRef, useState } from "react";
import { isDirty, useStore } from "../store";
import { addToSplit, closeTab, focusTab, MAX_SPLIT, moveTab, removeFromSplit, togglePin, useTabs, type Tab } from "../tabs";
import { folderOf, useFolders } from "../hubFolders";
import { AddTabButton } from "./AddTabButton";
import "../tabs.css";


function pointTarget(x: number, y: number): PositioningVirtualElement {
  return { getBoundingClientRect: () => ({ x, y, left: x, top: y, right: x, bottom: y, width: 0, height: 0 }) };
}

/** The document tabs, along the bottom of the window. */
/**
 * Where the fused tab lights its focused part: the part's share of the width between the
 * group's 10 px end padding, reaching the sloped end when it is the first or last part.
 */
function partRange(name: "lit" | "hover", index: number, parts: number): React.CSSProperties {
  if (index < 0) return {};
  const edge = (i: number) => (i <= 0 ? "0px" : i >= parts ? "100%" : `calc(10px + (100% - 20px) * ${i} / ${parts})`);
  return { [`--${name}-a`]: edge(index), [`--${name}-b`]: edge(index + 1) } as React.CSSProperties;
}

export function TabBar() {
  const tabs = useTabs((s) => s.tabs);
  const activeId = useTabs((s) => s.activeId);
  const split = useTabs((s) => s.split);
  const previews = useTabs((s) => s.previews);
  const dirty = useStore(isDirty);
  const [menu, setMenu] = useState<{ x: number; y: number; tab: Tab } | null>(null);
  const [dropOn, setDropOn] = useState<string | null>(null);
  const single = tabs.length < 2;
  // Tabs that don't fit scroll, fading out at the edge where more are hidden.
  const stripRef = useRef<HTMLDivElement>(null);
  const [fades, setFades] = useState({ left: false, right: false });
  const measureFades = useCallback(() => {
    const el = stripRef.current;
    if (!el) return;
    const left = el.scrollLeft > 1;
    const right = el.scrollLeft + el.clientWidth < el.scrollWidth - 1;
    setFades((f) => (f.left === left && f.right === right ? f : { left, right }));
  }, []);
  useEffect(() => {
    const el = stripRef.current;
    if (!el) return;
    const observer = new ResizeObserver(measureFades);
    observer.observe(el);
    [...el.children].forEach((c) => observer.observe(c));
    measureFades();
    return () => observer.disconnect();
  }, [tabs, split, measureFades]);
  // The bar slides away until the pointer comes near the bottom edge of the window.
  const [shown, setShown] = useState(false);
  const [suggesting, setSuggesting] = useState(false);
  // The part of the fused split tab under the pointer, lit through the group's background.
  const [hoverId, setHoverId] = useState<string | null>(null);
  const folders = useFolders((s) => s.folders);
  const moveToFolder = useFolders((s) => s.move);
  useEffect(() => {
    const near = (e: PointerEvent) => setShown(e.clientY > window.innerHeight - 64);
    const left = () => setShown(false);
    window.addEventListener("pointermove", near);
    document.documentElement.addEventListener("pointerleave", left);
    return () => {
      window.removeEventListener("pointermove", near);
      document.documentElement.removeEventListener("pointerleave", left);
    };
  }, []);

  const dragProps = (tab: Tab) => ({
    "data-tab-id": tab.id,
    onPointerDown: (e: React.PointerEvent) => startPointerDrag(e, tab.id, "data-tab-id", moveTab, setDropOn),
    onContextMenu: (e: React.MouseEvent) => {
      e.preventDefault();
      setMenu({ x: e.clientX, y: e.clientY, tab });
    },
    onClick: () => void focusTab(tab.id),
  });

  const pinned = tabs.filter((t) => t.pinned);
  const open = tabs.filter((t) => !t.pinned);
  const menuTab = menu?.tab;
  const menuInSplit = menuTab ? split.includes(menuTab.id) : false;
  const splitFull = (split.length || 1) >= MAX_SPLIT;

  return (
    <nav className={`tabbar${shown || menu || dropOn || suggesting ? " shown" : ""}`} aria-label="Open documents">
      <div
        ref={stripRef}
        onScroll={measureFades}
        className={`tabbar-strip${fades.left ? " fade-left" : ""}${fades.right ? " fade-right" : ""}`}
        role="tablist"
        // The wheel scrolls the tabs sideways once they no longer fit.
        onWheel={(e) => {
          if (!e.ctrlKey && e.deltaY) e.currentTarget.scrollLeft += e.deltaY;
        }}
      >
        {pinned.map((tab) => (
          <Tooltip
            key={tab.id}
            relationship="description"
            withArrow
            content={
              <div className="tab-preview">
                {previews[tab.path.toLowerCase()] && <img src={previews[tab.path.toLowerCase()]} alt="" />}
                <span>{tab.name}</span>
              </div>
            }
          >
            <button
              type="button"
              role="tab"
              aria-selected={tab.id === activeId}
              aria-label={tab.name}
              className={`tab-pin${tab.id === activeId ? " active" : ""}${dropOn === tab.id ? " drop" : ""}`}
              {...dragProps(tab)}
            >
              <span className="tab-dot" />
            </button>
          </Tooltip>
        ))}
        {open.map((tab) => {
          // Tabs shown in the split are drawn as one fused tab, split by a thin bar.
          const fused = split.includes(tab.id);
          if (fused && open.find((t) => split.includes(t.id)) !== tab) return null;
          const group = fused ? open.filter((t) => split.includes(t.id)) : [tab];
          const tabs = group.map((tab, i) => (
          <div
            key={tab.id}
            onPointerEnter={fused ? () => setHoverId(tab.id) : undefined}
            onPointerLeave={fused ? () => setHoverId((h) => (h === tab.id ? null : h)) : undefined}
            role="tab"
            tabIndex={0}
            aria-selected={tab.id === activeId}
            title={tab.path}
            className={`tab${tab.id === activeId ? " active" : ""}${fused ? " fused" : ""}${i > 0 ? " fused-next" : ""}${dropOn === tab.id ? " drop" : ""}`}
            onKeyDown={(e) => e.key === "Enter" && void focusTab(tab.id)}
            {...dragProps(tab)}
          >
            <span className="tab-name">
              {tab.id === activeId && dirty ? "• " : ""}
              {tab.name}
            </span>
            {!single && (
              <button
                type="button"
                className="tab-close"
                aria-label={`Close ${tab.name}`}
                onClick={(e) => {
                  e.stopPropagation();
                  void closeTab(tab.id);
                }}
              >
                <Dismiss12Regular />
              </button>
            )}
          </div>
          ));
          return fused ? (
            // Shrinks like separate tabs would, but never past the point its parts start to overlap.
            <div key="split-group" className="tab-group" style={{ minWidth: group.length * 90 + 20, ...partRange("lit", group.findIndex((t) => t.id === activeId), group.length), ...partRange("hover", hoverId && hoverId !== activeId ? group.findIndex((t) => t.id === hoverId) : -1, group.length) }}>
              {tabs}
            </div>
          ) : (
            tabs
          );
        })}
      </div>
      <AddTabButton onOpenChange={setSuggesting} />

      <Menu open={menu !== null} onOpenChange={(_, d) => !d.open && setMenu(null)} positioning={{ target: menu ? pointTarget(menu.x, menu.y) : undefined, position: "above", align: "start" }}>
        <MenuPopover>
          <MenuList>
            {menuTab && !menuInSplit && (
              <MenuItem icon={<SplitVertical20Regular />} disabled={splitFull || single} onClick={() => addToSplit(menuTab.id)}>
                Open in split
              </MenuItem>
            )}
            {menuTab && menuInSplit && (
              <MenuItem icon={<SplitVertical20Regular />} onClick={() => void removeFromSplit(menuTab.id)}>
                Remove from split
              </MenuItem>
            )}
            {menuTab && (
              <MenuItem icon={menuTab.pinned ? <PinOff20Regular /> : <Pin20Regular />} onClick={() => togglePin(menuTab.id)}>
                {menuTab.pinned ? "Unpin" : "Pin"}
              </MenuItem>
            )}
            {menuTab && (
              <Menu>
                <MenuTrigger disableButtonEnhancement>
                  <MenuItem icon={<FolderAdd20Regular />}>Add to folder</MenuItem>
                </MenuTrigger>
                <MenuPopover>
                  <MenuList>
                    {folders.length === 0 && <MenuItem disabled>No folders yet: make one on the home screen</MenuItem>}
                    {folders.map((f) => {
                      const here = folderOf(folders, menuTab.path)?.id === f.id;
                      return (
                        <MenuItem key={f.id} icon={here ? <Checkmark20Regular /> : <Folder20Regular />} disabled={here} onClick={() => moveToFolder([menuTab.path], f.id)}>
                          {f.name}
                        </MenuItem>
                      );
                    })}
                  </MenuList>
                </MenuPopover>
              </Menu>
            )}
            {menuTab && (
              <MenuItem icon={<Dismiss20Regular />} disabled={single} onClick={() => void closeTab(menuTab.id)}>
                Close
              </MenuItem>
            )}
          </MenuList>
        </MenuPopover>
      </Menu>
    </nav>
  );
}
