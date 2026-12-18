import { FluentProvider } from "@fluentui/react-components";
import { useCallback, useEffect, useMemo, useState } from "react";
import { confirmLeave, openPath } from "./actions";
import { stopBeforeClose } from "./ai/assistant";
import { backend, type SystemInfo } from "./backend";
import { ScaleDialog } from "./components/BlueprintMenu";
import { BusyOverlay, Notifier, PagePositionDialog, PasswordDialog, UnsavedDialog } from "./components/Dialogs";
import { DropOverlay } from "./components/DropOverlay";
import { OrganizeDialog } from "./components/OrganizeDialog";
import { Hub } from "./components/Hub";
import { SettingsDialog } from "./components/SettingsDialog";
import { SignatureDialog } from "./components/SignatureDialog";
import { Viewer } from "./components/Viewer";
import * as host from "./host";
import { useShortcuts } from "./shortcuts";
import { applyGlass } from "./glass";
import { isDirty, useStore } from "./store";
import { createTantouTheme } from "./theme";
import { APP_NAME } from "./appName";
import { addTab } from "./tabs";


/** Runs once per window, even under React's development double-mount. */
let booted = false;

/** Launches are handled one after another: an Explorer selection arrives as several
 *  launches a moment apart, and overlapping opens would cancel each other. */
let launches: Promise<void> = Promise.resolve();

/** Opens the first queued file unless a document already shows; the rest become tabs. */
function openLaunchFile(): Promise<void> {
  launches = launches.then(async () => {
    const paths = await backend.takeLaunchFile();
    if (!paths.length) return;
    const rest = useStore.getState().doc ? paths : paths.slice(1);
    if (rest.length < paths.length) await openPath(paths[0]);
    for (const path of rest) await addTab(path);
  }).catch(() => undefined);
  return launches;
}

/** Subscribes to a host event, coping with unmount before the subscription resolves. */
function useHostEvent(subscribe: () => Promise<() => void>): void {
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let disposed = false;
    void subscribe().then((fn) => (disposed ? fn() : (unlisten = fn)));
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [subscribe]);
}

export default function App() {
  const view = useStore((s) => s.view);
  const doc = useStore((s) => s.doc);
  const dirty = useStore(isDirty);
  const [system, setSystem] = useState<SystemInfo | null>(null);
  const [booting, setBooting] = useState(true);
  const theme = useMemo(() => createTantouTheme(system?.accentPalette?.length === 7 ? system.accentPalette : undefined), [system]);

  const refreshSystem = useCallback(() => {
    backend
      .systemInfo()
      .then(setSystem)
      .catch(() => undefined);
  }, []);

  useShortcuts();

  useEffect(() => {
    refreshSystem();
    if (booted) {
      setBooting(false);
      return;
    }
    booted = true;
    void openLaunchFile().finally(() => setBooting(false));
  }, [refreshSystem]);

  // Back in the window: the accent (and so the glass tint) may have followed a new wallpaper.
  useEffect(() => {
    window.addEventListener("focus", refreshSystem);
    return () => window.removeEventListener("focus", refreshSystem);
  }, [refreshSystem]);

  useHostEvent(useCallback(() => host.onOpenPending(() => void openLaunchFile()), []));
  useHostEvent(
    useCallback(
      () =>
        host.onCloseRequested(async () => {
          if (!(await confirmLeave())) return false;
          // An answer still streaming would otherwise keep the AI service busy after the window is gone.
          await stopBeforeClose();
          return true;
        }),
      [],
    ),
  );

  useEffect(() => {
    const title = view === "viewer" && doc ? `${dirty ? "*" : ""}${doc.name} - ${APP_NAME}` : APP_NAME;
    void host.setTitle(title).catch(() => undefined);
  }, [view, doc, dirty]);

  useEffect(() => {
    const root = document.documentElement.style;
    if (theme.colorBrandBackground) root.setProperty("--accent", String(theme.colorBrandBackground));
    if (theme.colorBrandForeground1) root.setProperty("--accent-text", String(theme.colorBrandForeground1));
    // Selection marks drawn on white pages need the darker shade of the accent.
    const onPage = system?.accentPalette?.[4];
    if (onPage) root.setProperty("--accent-page", onPage);
    applyGlass(system?.glass);
  }, [theme, system]);

  return (
    // No className on the provider: Fluent copies it onto the portal layer that holds
    // menus, dialogs and toasts, which must stay transparent and click-through.
    <FluentProvider theme={theme}>
      <div className="app">
        {view === "hub" && !booting && <Hub system={system} onSystemChanged={refreshSystem} />}
        <Viewer />
        <DropOverlay />
        <BusyOverlay />
        <PasswordDialog />
        <UnsavedDialog />
        <SignatureDialog />
        <PagePositionDialog />
        <ScaleDialog />
        <OrganizeDialog />
        <SettingsDialog system={system} />
        <Notifier />
      </div>
    </FluentProvider>
  );
}
