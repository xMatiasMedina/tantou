import { continueWork, lastSession } from "../tabs";
import { Button, Input, Menu, MenuItem, MenuList, MenuPopover, MenuTrigger, Spinner, Tooltip } from "@fluentui/react-components";
import {
  Add20Regular,
  ArrowLeft20Regular,
  Delete20Regular,
  DocumentPdf24Regular,
  Folder24Regular,
  FolderAdd20Regular,
  FolderArrowLeft20Regular,
  FolderOpen20Regular,
  History20Regular,
  Info20Regular,
  Open20Regular,
  Rename20Regular,
  Settings20Regular,
} from "@fluentui/react-icons";
import { open as pickFiles } from "@tauri-apps/plugin-dialog";
import { useCallback, useEffect, useMemo, useState } from "react";
import { openPath, openWithDialog } from "../actions";
import { APP_NAME } from "../appName";
import logo from "../assets/logo.webp";
import { backend, errorMessage, type RecentDocument, type SystemInfo } from "../backend";
import { folderOf, startTileDrag, useFolders, type HubFolder } from "../hubFolders";
import { notify, openSettings } from "../ui-bridge";
import { AddToFolderMenu } from "./AddToFolderMenu";
import "./hub-folders.css";

const relative = new Intl.RelativeTimeFormat(undefined, { numeric: "auto" });

function openedAgo(ms: number): string {
  const minutes = Math.round((ms - Date.now()) / 60000);
  if (Math.abs(minutes) < 1) return "Opened just now";
  if (Math.abs(minutes) < 60) return `Opened ${relative.format(minutes, "minute")}`;
  const hours = Math.round(minutes / 60);
  if (Math.abs(hours) < 24) return `Opened ${relative.format(hours, "hour")}`;
  const days = Math.round(hours / 24);
  if (Math.abs(days) < 30) return `Opened ${relative.format(days, "day")}`;
  return `Opened ${new Date(ms).toLocaleDateString()}`;
}

function RecentTile({ doc, onRemoved, inFolder }: { doc: RecentDocument; onRemoved: () => void; inFolder?: boolean }) {
  const move = useFolders((s) => s.move);
  const remove = async () => {
    await backend.removeRecent(doc.path);
    onRemoved();
  };
  return (
    <li>
      <Menu openOnContext positioning="below-start">
        <MenuTrigger disableButtonEnhancement>
          <button
            className="recent-tile"
            onClick={() => void openPath(doc.path)}
            onPointerDown={(e) => startTileDrag(e, doc.name, (target) => move([doc.path], target))}
            title={doc.path}
          >
            <span className="recent-paper">
              {doc.thumbnail ? (
                <img src={doc.thumbnail} alt="" draggable={false} />
              ) : (
                <span className="recent-blank">
                  <DocumentPdf24Regular />
                </span>
              )}
            </span>
            <span className="recent-name">{doc.name}</span>
            <span className="recent-meta">{doc.openedAt ? openedAgo(doc.openedAt) : "Not opened yet"}</span>
          </button>
        </MenuTrigger>
        <MenuPopover>
          <MenuList>
            <MenuItem icon={<Open20Regular />} onClick={() => void openPath(doc.path)}>
              Open
            </MenuItem>
            <MenuItem icon={<FolderOpen20Regular />} onClick={() => void backend.revealInFolder(doc.path).catch((e) => notify.error(errorMessage(e)))}>
              Show in folder
            </MenuItem>
            <AddToFolderMenu path={doc.path} />
            {inFolder ? (
              <MenuItem icon={<FolderArrowLeft20Regular />} onClick={() => move([doc.path], null)}>
                Remove from folder
              </MenuItem>
            ) : (
              <MenuItem icon={<Delete20Regular />} onClick={() => void remove()}>
                Remove from recent
              </MenuItem>
            )}
          </MenuList>
        </MenuPopover>
      </Menu>
    </li>
  );
}

function FolderTile({ folder, editing, onOpen, onEdited }: { folder: HubFolder; editing: boolean; onOpen: () => void; onEdited: () => void }) {
  const { rename, remove } = useFolders.getState();
  const [name, setName] = useState(folder.name);
  const [renaming, setRenaming] = useState(editing);
  const finish = () => {
    rename(folder.id, name);
    setRenaming(false);
    onEdited();
  };
  if (renaming) {
    return (
      <li className="folder-tile folder-editing">
        <Folder24Regular />
        <Input
          autoFocus
          size="small"
          aria-label="Folder name"
          value={name}
          onFocus={(e) => e.currentTarget.select()}
          onChange={(_, d) => setName(d.value)}
          onBlur={finish}
          onKeyDown={(e) => {
            if (e.key === "Enter") finish();
            if (e.key === "Escape") {
              setName(folder.name);
              setRenaming(false);
              onEdited();
            }
          }}
        />
      </li>
    );
  }
  return (
    <li>
      <Menu openOnContext positioning="below-start">
        <MenuTrigger disableButtonEnhancement>
          <button className="folder-tile" data-drop={folder.id} onClick={onOpen} title={folder.name}>
            <Folder24Regular />
            <span className="folder-name">{folder.name}</span>
            <span className="folder-count">{folder.paths.length}</span>
          </button>
        </MenuTrigger>
        <MenuPopover>
          <MenuList>
            <MenuItem icon={<Open20Regular />} onClick={onOpen}>
              Open
            </MenuItem>
            <MenuItem icon={<Add20Regular />} onClick={() => void addToFolder(folder.id)}>
              Add PDFs…
            </MenuItem>
            <MenuItem icon={<Rename20Regular />} onClick={() => setRenaming(true)}>
              Rename
            </MenuItem>
            <MenuItem icon={<Delete20Regular />} onClick={() => remove(folder.id)}>
              Delete folder
            </MenuItem>
          </MenuList>
        </MenuPopover>
      </Menu>
    </li>
  );
}

/** Lets the user browse for PDFs and files them in `folderId`. */
async function addToFolder(folderId: string): Promise<void> {
  const picked = await pickFiles({ multiple: true, directory: false, filters: [{ name: "PDF documents", extensions: ["pdf"] }] });
  const paths = picked === null ? [] : Array.isArray(picked) ? picked : [picked];
  if (paths.length) useFolders.getState().move(paths, folderId);
}

const nameOf = (path: string) => path.split(/[\\/]/).pop() ?? path;

export function Hub({ system, onSystemChanged }: { system: SystemInfo | null; onSystemChanged: () => void }) {
  const [recents, setRecents] = useState<RecentDocument[] | null>(null);
  const folders = useFolders((s) => s.folders);
  const [openFolder, setOpenFolder] = useState<string | null>(null);
  const [editingFolder, setEditingFolder] = useState<string | null>(null);
  const current = folders.find((f) => f.id === openFolder) ?? null;
  const loose = useMemo(() => (recents ?? []).filter((d) => !folderOf(folders, d.path)), [recents, folders]);
  const folderDocs = useMemo<RecentDocument[]>(
    () =>
      current?.paths.map(
        (path) =>
          recents?.find((d) => d.path.toLowerCase() === path.toLowerCase()) ?? { path, name: nameOf(path), folder: "", openedAt: 0 },
      ) ?? [],
    [current, recents],
  );
  const newFolder = () => {
    const id = useFolders.getState().create("New folder");
    setEditingFolder(id);
  };
  const refresh = useCallback(() => {
    backend
      .listRecent()
      .then(setRecents)
      .catch(() => setRecents([]));
  }, []);

  useEffect(() => {
    refresh();
    const onFocus = () => {
      refresh();
      onSystemChanged();
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [refresh, onSystemChanged]);

  return (
    <main className="hub">
      <header className="hub-head">
        <div className="hub-brand">
          <img className="hub-logo" src={logo} alt="" draggable={false} />
          <h1 className="hub-title" lang="ja">{APP_NAME}</h1>
        </div>
        <div className="hub-actions">
          <Tooltip content="Settings" relationship="label" withArrow>
            <Button appearance="subtle" icon={<Settings20Regular />} onClick={openSettings} />
          </Tooltip>
          {recents && recents.length > 0 && (
            <Tooltip content={lastSession()?.tabs.map((t) => t.name).join(", ") ?? recents[0].path} relationship="description" withArrow>
              <Button icon={<History20Regular />} onClick={() => void continueWork(recents[0]?.path)}>
                Continue
              </Button>
            </Tooltip>
          )}
          <Button appearance="primary" icon={<FolderOpen20Regular />} onClick={() => void openWithDialog()}>
            Open a PDF
          </Button>
        </div>
      </header>

      {system && !system.isDefaultPdfApp && (
        <div className="default-banner" role="status">
          <Info20Regular />
          <span>{APP_NAME} isn't your default PDF app yet, so PDFs still open somewhere else.</span>
          <Button appearance="subtle" size="small" onClick={() => void backend.openDefaultAppsSettings()}>
            Make {APP_NAME} the default
          </Button>
        </div>
      )}

      {recents === null ? (
        <div className="hub-empty">
          <Spinner size="small" />
        </div>
      ) : current ? (
        <section className="hub-section" aria-labelledby="folder-heading">
          <div className="hub-section-head">
            <Button appearance="subtle" icon={<ArrowLeft20Regular />} data-drop="recent" onClick={() => setOpenFolder(null)} aria-label="Back to recent" />
            <h2 id="folder-heading" className="hub-section-title">
              {current.name}
            </h2>
            <Button appearance="subtle" size="small" icon={<Add20Regular />} onClick={() => void addToFolder(current.id)}>
              Add PDFs
            </Button>
          </div>
          {folderDocs.length === 0 ? (
            <p className="hub-empty-text folder-empty">Drag PDFs here from Recent, or add them with Add PDFs.</p>
          ) : (
            <ul className="recent-grid" aria-label={`PDFs in ${current.name}`}>
              {folderDocs.map((doc) => (
                <RecentTile key={doc.path} doc={doc} onRemoved={refresh} inFolder />
              ))}
            </ul>
          )}
          <p className="folder-hint">Drag a PDF onto the back arrow to take it out of the folder.</p>
        </section>
      ) : (
        <>
          <section className="hub-section hub-folders" aria-labelledby="folders-heading">
            <div className="hub-section-head">
              <h2 id="folders-heading" className="hub-section-title">
                Folders
              </h2>
              <Button appearance="subtle" size="small" icon={<FolderAdd20Regular />} onClick={newFolder}>
                New folder
              </Button>
            </div>
            {folders.length > 0 && (
              <ul className="folder-grid" aria-label="Folders">
                {folders.map((f) => (
                  <FolderTile key={f.id} folder={f} editing={editingFolder === f.id} onOpen={() => setOpenFolder(f.id)} onEdited={() => setEditingFolder(null)} />
                ))}
              </ul>
            )}
          </section>
          {loose.length === 0 ? (
            <div className="hub-empty" data-drop="recent">
              <p className="hub-empty-title">No recent PDFs</p>
              <p className="hub-empty-text">Open a PDF, or drop one anywhere in this window.</p>
            </div>
          ) : (
            <section className="hub-section" aria-labelledby="recent-heading" data-drop="recent">
              <h2 id="recent-heading" className="hub-section-title">
                Recent
              </h2>
              <ul className="recent-grid" aria-label="Recent documents">
                {loose.map((doc) => (
                  <RecentTile key={doc.path} doc={doc} onRemoved={refresh} />
                ))}
              </ul>
            </section>
          )}
        </>
      )}
    </main>
  );
}
