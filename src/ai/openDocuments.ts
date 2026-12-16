// The PDFs open in this window, as the assistant names them: the focused one
// (the only one that can be edited) and the other tabs, which can be read.
import { useStore } from "../store";
import { useTabs } from "../tabs";

export interface OpenDocument {
  path: string;
  /** File name, with its folder when two open files share a name. */
  label: string;
  focused: boolean;
}

export const samePath = (a: string | null | undefined, b: string | null | undefined) => !!a && !!b && a.toLowerCase() === b.toLowerCase();

export function openDocuments(): OpenDocument[] {
  const focusedPath = useStore.getState().doc?.path ?? null;
  const tabs = useTabs.getState().tabs;
  return tabs.map((t) => {
    const twin = tabs.some((o) => o !== t && o.name.toLowerCase() === t.name.toLowerCase());
    const folder = t.path.split(/[\\/]/).at(-2);
    return { path: t.path, label: twin && folder ? `${t.name} (in ${folder})` : t.name, focused: samePath(t.path, focusedPath) };
  });
}

export const labelOf = (path: string): string => openDocuments().find((d) => samePath(d.path, path))?.label ?? path.split(/[\\/]/).pop() ?? path;

const only = <T,>(list: T[]): T | undefined => (list.length === 1 ? list[0] : undefined);

/** The open PDF a name refers to: exact, without ".pdf", or an unambiguous part of it. */
export function findDocument(name: string): OpenDocument {
  const docs = openDocuments();
  const key = name.trim().toLowerCase();
  const bare = (s: string) => s.toLowerCase().replace(/\.pdf$/, "");
  const hit =
    docs.find((d) => d.label.toLowerCase() === key || d.path.toLowerCase() === key) ??
    only(docs.filter((d) => bare(d.label) === bare(key))) ??
    only(docs.filter((d) => d.label.toLowerCase().includes(bare(key))));
  if (hit) return hit;
  throw new Error(`no open PDF is called "${name}". Open PDFs: ${docs.map((d) => `"${d.label}"`).join(", ")}.`);
}
