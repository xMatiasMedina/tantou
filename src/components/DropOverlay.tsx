// Files dragged in from Explorer: on the hub they open; over a document the
// window splits into "open instead" and "add as pages".
import { useEffect, useState } from "react";
import { addPages, openPath } from "../actions";
import { onFileDrop } from "../host";
import { useStore } from "../store";
import { notify } from "../ui-bridge";

type Zone = "open" | "add";

const isPdf = (p: string) => /\.pdf$/i.test(p);
const isPageSource = (p: string) => /\.(pdf|png|jpe?g)$/i.test(p);

export function DropOverlay() {
  const view = useStore((s) => s.view);
  const name = useStore((s) => s.doc?.name);
  const [zone, setZone] = useState<Zone | null>(null);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let disposed = false;
    const zoneAt = (x: number): Zone => (useStore.getState().view === "viewer" && x > window.innerWidth / 2 ? "add" : "open");
    void onFileDrop((state) => {
      if (state.kind === "leave") return setZone(null);
      if (state.kind === "over") return setZone(zoneAt(state.x));
      setZone(null);
      if (useStore.getState().busy) return;
      if (zoneAt(state.x) === "add") {
        const files = state.paths.filter(isPageSource);
        if (files.length) void addPages(files);
        else notify.info("Only PDFs and PNG or JPEG images can be added as pages.");
        return;
      }
      const pdf = state.paths.find(isPdf);
      if (pdf) void openPath(pdf);
      else notify.info("Drop a PDF to open it.");
    }).then((fn) => (disposed ? fn() : (unlisten = fn)));
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  if (!zone) return null;
  if (view === "hub") {
    return (
      <div className="drop-overlay">
        <div className="drop-zone on">Drop to open</div>
      </div>
    );
  }
  return (
    <div className="drop-overlay split">
      <div className={`drop-zone${zone === "open" ? " on" : ""}`}>Open instead</div>
      <div className={`drop-zone${zone === "add" ? " on" : ""}`}>Add as pages to "{name}"</div>
    </div>
  );
}
