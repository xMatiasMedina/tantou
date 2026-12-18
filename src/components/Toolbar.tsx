import { Button, Divider, Menu, MenuDivider, MenuItem, MenuList, MenuPopover, MenuTrigger, ToggleButton, Tooltip } from "@fluentui/react-components";
import {
  ArrowReset20Regular,
  ArrowRedo20Regular,
  ArrowClockwise20Regular,
  ArrowRotateClockwise20Regular,
  ArrowRotateCounterclockwise20Regular,
  ArrowUndo20Regular,
  ChevronLeft20Regular,
  ChevronRight20Regular,
  DocumentMultiple20Regular,
  FolderOpen20Regular,
  FullScreenMaximize20Regular,
  Ruler20Regular,
  Home20Regular,
  InkingTool20Regular,
  MoreHorizontal20Regular,
  Open20Regular,
  PanelLeft20Regular,
  Print20Regular,
  Save20Regular,
  SaveEdit20Regular,
  Search20Regular,
  Settings20Regular,
  Signature20Regular,
  Image20Regular,
  ArrowUpRight20Regular,
  ChevronDown12Regular,
  Circle20Regular,
  Line20Regular,
  Shapes20Regular,
  Square20Regular,
  Sparkle20Regular,
  TextAddT20Regular,
  ZoomIn20Regular,
  ZoomOut20Regular,
} from "@fluentui/react-icons";
import { useEffect, useState, type ReactElement } from "react";
import { closeToHub, controller, insertImage, insertShape, openWithDialog, print, refreshDocument, revealCurrent, revertToSaved, save, sign } from "../actions";
import { toggleAssistant, useAssistant } from "../ai/assistant";
import { BlueprintMenu } from "./BlueprintMenu";
import { toggleRuler, useRuler } from "./Ruler";
import { toggleFullscreen } from "../host";
import { isDirty, useStore } from "../store";
import { openOrganize, openSettings } from "../ui-bridge";

function Tip({ label, children }: { label: string; children: ReactElement }) {
  return (
    <Tooltip content={label} relationship="label" withArrow positioning="below">
      {children}
    </Tooltip>
  );
}

const ZOOM_PRESETS: [string, string][] = [
  ["auto", "Automatic"],
  ["page-width", "Fit width"],
  ["page-fit", "Fit page"],
];
const ZOOM_LEVELS = [0.5, 0.75, 1, 1.25, 1.5, 2, 3, 4];

function PageField() {
  const currentPage = useStore((s) => s.currentPage);
  const pageCount = useStore((s) => s.pageCount);
  const [draft, setDraft] = useState(String(currentPage));
  useEffect(() => setDraft(String(currentPage)), [currentPage]);
  return (
    <span className="page-field">
      <input
        aria-label="Page number"
        value={draft}
        inputMode="numeric"
        onChange={(e) => setDraft(e.target.value.replace(/\D/g, ""))}
        onFocus={(e) => e.target.select()}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            controller.goToPage(Number(draft) || currentPage);
            (e.target as HTMLInputElement).blur();
          } else if (e.key === "Escape") {
            setDraft(String(currentPage));
            (e.target as HTMLInputElement).blur();
          }
        }}
        onBlur={() => setDraft(String(currentPage))}
        style={{ width: `${Math.max(2, String(pageCount).length) + 1.2}ch` }}
      />
      <span className="page-total">/ {pageCount}</span>
    </span>
  );
}

export function Toolbar() {
  const doc = useStore((s) => s.doc);
  const sidebarOpen = useStore((s) => s.sidebarOpen);
  const toggleSidebar = useStore((s) => s.toggleSidebar);
  const currentPage = useStore((s) => s.currentPage);
  const pageCount = useStore((s) => s.pageCount);
  const scale = useStore((s) => s.scale);
  const tool = useStore((s) => s.tool);
  const setTool = useStore((s) => s.setTool);
  const drawing = tool === "draw" || tool === "erase";
  const setFindOpen = useStore((s) => s.setFindOpen);
  const busy = useStore((s) => s.busy);
  const dirty = useStore(isDirty);
  const canUndo = useStore((s) => s.past.length > 0);
  const canRedo = useStore((s) => s.future.length > 0);
  const undo = useStore((s) => s.undo);
  const redo = useStore((s) => s.redo);
  const disabled = busy !== null;
  const assistantOpen = useAssistant((s) => s.open);
  const ruler = useRuler((s) => s.shown);

  return (
    <div className="toolbar" role="toolbar" aria-label="Document">
      <div className="tb-group tb-start">
        <Tip label="Home (Ctrl+W)">
          <Button appearance="subtle" icon={<Home20Regular />} aria-label="Home" onClick={() => void closeToHub()} disabled={disabled} />
        </Tip>
        <Tip label="Pages">
          <ToggleButton appearance="subtle" icon={<PanelLeft20Regular />} aria-label="Pages" checked={sidebarOpen} onClick={toggleSidebar} />
        </Tip>
        <Tip label="Refresh: reload the file from disk">
          <Button appearance="subtle" icon={<ArrowClockwise20Regular />} aria-label="Refresh" onClick={() => void refreshDocument()} disabled={disabled} />
        </Tip>
        <span className="doc-name" title={doc?.path}>
          {doc?.name}
          {dirty && <span className="dirty-dot" title="Unsaved changes" />}
        </span>
      </div>

      <div className="tb-group tb-center">
        <Tip label="Previous page">
          <Button appearance="subtle" icon={<ChevronLeft20Regular />} aria-label="Previous page" disabled={currentPage <= 1} onClick={() => controller.goToPage(currentPage - 1)} />
        </Tip>
        <PageField />
        <Tip label="Next page">
          <Button appearance="subtle" icon={<ChevronRight20Regular />} aria-label="Next page" disabled={currentPage >= pageCount} onClick={() => controller.goToPage(currentPage + 1)} />
        </Tip>
        <Divider vertical className="tb-divider" />
        <Tip label="Zoom out (Ctrl+−)">
          <Button appearance="subtle" className="tb-zoom" icon={<ZoomOut20Regular />} aria-label="Zoom out" onClick={() => controller.zoom(-1)} />
        </Tip>
        <Menu positioning="below">
          <MenuTrigger disableButtonEnhancement>
            <Button appearance="subtle" className="zoom-value" aria-label="Zoom level">
              {Math.round(scale * 100)}%
            </Button>
          </MenuTrigger>
          <MenuPopover>
            <MenuList>
              {ZOOM_PRESETS.map(([value, label]) => (
                <MenuItem key={value} onClick={() => controller.setScale(value)}>
                  {label}
                </MenuItem>
              ))}
              <MenuDivider />
              {ZOOM_LEVELS.map((level) => (
                <MenuItem key={level} onClick={() => controller.setScale(String(level))}>
                  {Math.round(level * 100)}%
                </MenuItem>
              ))}
            </MenuList>
          </MenuPopover>
        </Menu>
        <Tip label="Zoom in (Ctrl+=)">
          <Button appearance="subtle" className="tb-zoom" icon={<ZoomIn20Regular />} aria-label="Zoom in" onClick={() => controller.zoom(1)} />
        </Tip>
      </div>

      <div className="tb-group tb-end">
        <Tip label="Add text: click where it goes">
          <ToggleButton appearance="subtle" icon={<TextAddT20Regular />} checked={tool === "text"} onClick={() => setTool(tool === "text" ? "none" : "text")} disabled={disabled} aria-label="Text" />
        </Tip>
        <Tip label="Draw on the page">
          <ToggleButton appearance="subtle" icon={<InkingTool20Regular />} checked={drawing} onClick={() => setTool(drawing ? "none" : "draw")} disabled={disabled} aria-label="Draw" />
        </Tip>
        <Tip label="Ruler: move it, turn it, draw straight along it">
          <ToggleButton appearance="subtle" icon={<Ruler20Regular />} aria-label="Ruler" checked={ruler} onClick={toggleRuler} />
        </Tip>
        <Tip label="Insert a PNG or JPEG image">
          <Button appearance="subtle" icon={<Image20Regular />} onClick={() => void insertImage()} disabled={disabled} aria-label="Image" />
        </Tip>
        <Menu positioning="below-end">
          <MenuTrigger disableButtonEnhancement>
            <Tooltip content="Add a shape: rectangle, ellipse, line or arrow" relationship="label" withArrow positioning="below">
              <Button appearance="subtle" icon={<Shapes20Regular />} disabled={disabled} aria-label="Shapes">
                <ChevronDown12Regular className="tb-chevron" />
              </Button>
            </Tooltip>
          </MenuTrigger>
          <MenuPopover>
            <MenuList>
              <MenuItem icon={<Square20Regular />} onClick={() => insertShape("rect")}>
                Rectangle
              </MenuItem>
              <MenuItem icon={<Circle20Regular />} onClick={() => insertShape("ellipse")}>
                Ellipse
              </MenuItem>
              <MenuItem icon={<Line20Regular />} onClick={() => insertShape("line")}>
                Line
              </MenuItem>
              <MenuItem icon={<ArrowUpRight20Regular />} onClick={() => insertShape("arrow")}>
                Arrow
              </MenuItem>
            </MenuList>
          </MenuPopover>
        </Menu>
        <Tip label="Add a signature">
          <Button appearance="subtle" icon={<Signature20Regular />} onClick={() => void sign()} disabled={disabled} aria-label="Sign" />
        </Tip>
        <Tip label="Organize pages: add, remove or split">
          <Button appearance="subtle" icon={<DocumentMultiple20Regular />} onClick={openOrganize} disabled={disabled} aria-label="Organize" />
        </Tip>
        <BlueprintMenu disabled={disabled} />
        <Tip label="AI Assistant (Ctrl+B)">
          <ToggleButton appearance="subtle" icon={<Sparkle20Regular />} checked={assistantOpen} onClick={() => toggleAssistant()} aria-label="Assistant" />
        </Tip>
        <Divider vertical className="tb-divider" />
        {(canUndo || canRedo) && (
          <>
            <Tip label="Undo (Ctrl+Z)">
              <Button appearance="subtle" icon={<ArrowUndo20Regular />} aria-label="Undo" disabled={!canUndo} onClick={undo} />
            </Tip>
            <Tip label="Redo (Ctrl+Y)">
              <Button appearance="subtle" icon={<ArrowRedo20Regular />} aria-label="Redo" disabled={!canRedo} onClick={redo} />
            </Tip>
          </>
        )}
        <Tip label="Find (Ctrl+F)">
          <Button appearance="subtle" icon={<Search20Regular />} aria-label="Find" onClick={() => setFindOpen(true)} />
        </Tip>
        <Tip label="Print (Ctrl+P)">
          <Button appearance="subtle" icon={<Print20Regular />} aria-label="Print" onClick={() => void print()} disabled={disabled} />
        </Tip>
        <Tip label={dirty ? "Save (Ctrl+S)" : "No changes to save"}>
          <Button appearance={dirty ? "primary" : "subtle"} icon={<Save20Regular />} aria-label="Save" onClick={() => void save(false)} disabled={!dirty || disabled} />
        </Tip>
        <Menu positioning="below-end">
          <MenuTrigger disableButtonEnhancement>
            <Tooltip content="More" relationship="label" withArrow positioning="below">
              <Button appearance="subtle" icon={<MoreHorizontal20Regular />} aria-label="More" />
            </Tooltip>
          </MenuTrigger>
          <MenuPopover>
            <MenuList>
              <MenuItem icon={<Open20Regular />} secondaryContent="Ctrl+O" onClick={() => void openWithDialog()}>
                Open…
              </MenuItem>
              <MenuItem icon={<SaveEdit20Regular />} secondaryContent="Ctrl+Shift+S" onClick={() => void save(true)} disabled={disabled}>
                Save as…
              </MenuItem>
              <MenuDivider />
              <MenuItem icon={<ArrowRotateCounterclockwise20Regular />} onClick={() => controller.rotate(-90)}>
                Rotate view left
              </MenuItem>
              <MenuItem icon={<ArrowRotateClockwise20Regular />} onClick={() => controller.rotate(90)}>
                Rotate view right
              </MenuItem>
              <MenuItem icon={<FullScreenMaximize20Regular />} secondaryContent="F11" onClick={() => void toggleFullscreen()}>
                Full screen
              </MenuItem>
              <MenuDivider />
              <MenuItem icon={<FolderOpen20Regular />} onClick={() => void revealCurrent()}>
                Show in folder
              </MenuItem>
              <MenuItem icon={<ArrowReset20Regular />} onClick={() => void revertToSaved()}>
                Reset to last save
              </MenuItem>
              <MenuDivider />
              <MenuItem icon={<Settings20Regular />} onClick={openSettings}>
                Settings
              </MenuItem>
            </MenuList>
          </MenuPopover>
        </Menu>
      </div>
    </div>
  );
}
