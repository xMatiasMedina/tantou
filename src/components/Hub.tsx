import { Button, Menu, MenuItem, MenuList, MenuPopover, MenuTrigger, Spinner, Tooltip } from "@fluentui/react-components";
import { Delete20Regular, DocumentPdf24Regular, FolderOpen20Regular, History20Regular, Info20Regular, Open20Regular, Settings20Regular } from "@fluentui/react-icons";
import { useCallback, useEffect, useState } from "react";
import { openPath, openWithDialog } from "../actions";
import { APP_NAME } from "../appName";
import logo from "../assets/logo.webp";
import { backend, errorMessage, type RecentDocument, type SystemInfo } from "../backend";
import { notify, openSettings } from "../ui-bridge";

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

function RecentTile({ doc, onRemoved }: { doc: RecentDocument; onRemoved: () => void }) {
  const remove = async () => {
    await backend.removeRecent(doc.path);
    onRemoved();
  };
  return (
    <li>
      <Menu openOnContext positioning="below-start">
        <MenuTrigger disableButtonEnhancement>
          <button className="recent-tile" onClick={() => void openPath(doc.path)} title={doc.path}>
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
            <span className="recent-meta">{openedAgo(doc.openedAt)}</span>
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
            <MenuItem icon={<Delete20Regular />} onClick={() => void remove()}>
              Remove from recent
            </MenuItem>
          </MenuList>
        </MenuPopover>
      </Menu>
    </li>
  );
}

export function Hub({ system, onSystemChanged }: { system: SystemInfo | null; onSystemChanged: () => void }) {
  const [recents, setRecents] = useState<RecentDocument[] | null>(null);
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
            <Tooltip content={recents[0].path} relationship="description" withArrow>
              <Button icon={<History20Regular />} onClick={() => void openPath(recents[0].path)}>
                Continue {recents[0].name}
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
      ) : recents.length === 0 ? (
        <div className="hub-empty">
          <p className="hub-empty-title">No recent PDFs</p>
          <p className="hub-empty-text">Open a PDF, or drop one anywhere in this window.</p>
        </div>
      ) : (
        <section className="hub-section" aria-labelledby="recent-heading">
          <h2 id="recent-heading" className="hub-section-title">
            Recent
          </h2>
          <ul className="recent-grid" aria-label="Recent documents">
            {recents.map((doc) => (
              <RecentTile key={doc.path} doc={doc} onRemoved={refresh} />
            ))}
          </ul>
        </section>
      )}
    </main>
  );
}
