// Each document's zoom, rotation and scroll position, by file, so a document that
// moves between a tab, the main pane and a split pane comes back exactly as it was.
import type { ViewState } from "./pdf/controller";

const views = new Map<string, ViewState>();

export function rememberView(path: string, view: ViewState | undefined): void {
  if (view) views.set(path.toLowerCase(), view);
}

export function recallView(path: string): ViewState | undefined {
  return views.get(path.toLowerCase());
}
