// The Organize pop-up: + adds pages (from files or a blank one), − removes
// pages or splits the document into several files. Removing and splitting
// show the pages first, in a preview that can be expanded.
import {
  Button,
  CompoundButton,
  Dialog,
  DialogActions,
  DialogBody,
  DialogContent,
  DialogSurface,
  DialogTitle,
  Field,
  Input,
  Tab,
  TabList,
} from "@fluentui/react-components";
import {
  Add20Regular,
  ArrowMaximize20Regular,
  ArrowMinimize20Regular,
  Cut20Regular,
  DocumentArrowDown20Regular,
  DocumentArrowUp20Regular,
  DocumentOnePageAdd20Regular,
  Subtract20Regular,
} from "@fluentui/react-icons";
import { useEffect, useMemo, useRef, useState } from "react";
import { addBlankPage, addPagesFromFiles, controller, removePages, splitDocument } from "../actions";
import type { PageRange } from "../backend";
import { renderPage } from "../pdf/render";
import { useStore } from "../store";
import { useBridge } from "../ui-bridge";
import { AfterPage } from "./AfterPage";

type Side = "add" | "remove";
type RemoveMode = "pages" | "split";

/** Page numbers from text such as "3", "2-5" or "1, 4-6"; `max` is the highest allowed. */
export function parsePages(text: string, max: number): { pages: number[]; error?: string } {
  const tokens = text
    .replace(/\s*[-–~〜]\s*/g, "-")
    .split(/[\s,;、]+/)
    .filter(Boolean);
  const pages = new Set<number>();
  for (const token of tokens) {
    const match = /^(\d+)(?:-(\d+))?$/.exec(token);
    if (!match) return { pages: [], error: 'Use page numbers like 3 or 2-5, separated by commas.' };
    const a = Number(match[1]);
    const b = match[2] === undefined ? a : Number(match[2]);
    const [from, to] = a <= b ? [a, b] : [b, a];
    if (from < 1 || to > max) return { pages: [], error: max === 1 ? "Only page 1 can be used here." : `Use pages from 1 to ${max}.` };
    for (let p = from; p <= to; p++) pages.add(p);
  }
  return { pages: [...pages].sort((x, y) => x - y) };
}

/** "1-3, 5" for [1, 2, 3, 5]. */
export function formatPages(pages: number[]): string {
  const sorted = [...new Set(pages)].sort((a, b) => a - b);
  const out: string[] = [];
  for (let i = 0; i < sorted.length; i++) {
    const start = sorted[i];
    while (i + 1 < sorted.length && sorted[i + 1] === sorted[i] + 1) i++;
    out.push(sorted[i] === start ? String(start) : `${start}-${sorted[i]}`);
  }
  return out.join(", ");
}

/** The parts a set of cuts makes: a cut after page n ends a part at n. */
export function partsFromCuts(cuts: number[], total: number): PageRange[] {
  const ends = [...new Set(cuts)].filter((c) => c >= 1 && c < total).sort((a, b) => a - b);
  const parts: PageRange[] = [];
  let start = 1;
  for (const end of [...ends, total]) {
    parts.push({ start, end });
    start = end + 1;
  }
  return parts;
}

const rangeLabel = (p: PageRange) => (p.start === p.end ? `page ${p.start}` : `pages ${p.start}–${p.end}`);

function listParts(parts: PageRange[]): string {
  const labels = parts.map(rangeLabel);
  return labels.length > 1 ? `${labels.slice(0, -1).join(", ")} and ${labels[labels.length - 1]}` : labels[0];
}

// Previews render one page at a time so they never compete with the main view.
let queue: Promise<unknown> = Promise.resolve();
const enqueue = (job: () => Promise<unknown>) => (queue = queue.then(job, job));
const RENDER_WIDTH = 180;

function PreviewPage({ page, marked, part, onClick, label }: { page: number; marked?: boolean; part?: number; onClick: () => void; label: string }) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const buttonRef = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    const canvas = canvasRef.current;
    const button = buttonRef.current;
    if (!canvas || !button) return;
    let cancelled = false;
    const observer = new IntersectionObserver(
      (entries) => {
        if (!entries.some((e) => e.isIntersecting)) return;
        observer.disconnect();
        enqueue(async () => {
          const doc = controller.document;
          if (cancelled || !doc || page > doc.numPages) return;
          const { aspect } = await renderPage(doc, page, RENDER_WIDTH, canvas);
          canvas.style.aspectRatio = String(aspect);
          canvas.classList.add("ready");
        });
      },
      { rootMargin: "200px" },
    );
    observer.observe(button);
    return () => {
      cancelled = true;
      observer.disconnect();
    };
  }, [page]);
  return (
    <button
      ref={buttonRef}
      type="button"
      className={`preview-page${marked ? " marked" : ""}${part !== undefined ? ` part-${part % 2}` : ""}`}
      onClick={onClick}
      aria-pressed={marked}
      aria-label={label}
    >
      <canvas ref={canvasRef} />
      <span className="preview-number">
        {page}
        {part !== undefined && <span className="preview-part"> · file {part + 1}</span>}
      </span>
    </button>
  );
}

export function OrganizeDialog() {
  const open = useBridge((s) => s.organize);
  const total = useStore((s) => s.pageCount);
  const [side, setSide] = useState<Side>("add");
  const [mode, setMode] = useState<RemoveMode>("pages");
  const [expanded, setExpanded] = useState(false);
  const [removeText, setRemoveText] = useState("");
  const [cutText, setCutText] = useState("");

  useEffect(() => {
    if (!open) return;
    setExpanded(false);
    setRemoveText("");
    setCutText("");
  }, [open]);

  const close = () => useBridge.setState({ organize: false });
  const run = (job: () => Promise<unknown>) => {
    close();
    void job();
  };

  const removal = useMemo(() => parsePages(removeText, total), [removeText, total]);
  const removing = new Set(removal.pages);
  const removeError = removal.error ?? (removing.size && removing.size >= total ? "A PDF needs at least one page." : undefined);
  const toggleRemoved = (page: number) => {
    const next = new Set(removing);
    if (next.has(page)) next.delete(page);
    else next.add(page);
    setRemoveText(formatPages([...next]));
  };

  const cutting = useMemo(() => parsePages(cutText, Math.max(1, total - 1)), [cutText, total]);
  const cutError = total < 2 ? "A one-page PDF can't be split." : cutting.error;
  const cuts = cutError ? [] : cutting.pages;
  const parts = partsFromCuts(cuts, total);
  const partOf = (page: number) => parts.findIndex((p) => page >= p.start && page <= p.end);
  const toggleCut = (after: number) =>
    setCutText((cuts.includes(after) ? cuts.filter((c) => c !== after) : [...cuts, after]).sort((a, b) => a - b).join(", "));

  const pages = Array.from({ length: total }, (_, i) => i + 1);
  const showPreview = side === "remove";

  return (
    <Dialog open={open} onOpenChange={(_, d) => !d.open && close()}>
      <DialogSurface className={`organize-dialog${expanded && showPreview ? " expanded" : ""}`}>
        <DialogBody>
          <DialogTitle
            action={
              showPreview ? (
                <Button
                  appearance="subtle"
                  icon={expanded ? <ArrowMinimize20Regular /> : <ArrowMaximize20Regular />}
                  aria-label={expanded ? "Make the preview smaller" : "Expand the preview"}
                  title={expanded ? "Make the preview smaller" : "Expand the preview"}
                  onClick={() => setExpanded(!expanded)}
                />
              ) : undefined
            }
          >
            Organize pages
          </DialogTitle>
          <DialogContent className="organize-content">
            <TabList selectedValue={side} onTabSelect={(_, d) => setSide(d.value as Side)} className="organize-tabs">
              <Tab value="add" icon={<Add20Regular />}>
                Add
              </Tab>
              <Tab value="remove" icon={<Subtract20Regular />}>
                Remove or split
              </Tab>
            </TabList>

            {side === "add" && (
              <div className="position-choices">
                <CompoundButton icon={<DocumentArrowDown20Regular />} secondaryContent="Pages from PDFs or images, after the last page" onClick={() => run(() => addPagesFromFiles("end"))}>
                  At the end
                </CompoundButton>
                <CompoundButton icon={<DocumentArrowUp20Regular />} secondaryContent="Pages from PDFs or images, before the first page" onClick={() => run(() => addPagesFromFiles("start"))}>
                  At the start
                </CompoundButton>
                <CompoundButton icon={<DocumentOnePageAdd20Regular />} secondaryContent="One empty page, the same size as the last page" onClick={() => run(() => addBlankPage("end"))}>
                  Blank page at the end
                </CompoundButton>
                <AfterPage
                  pages={controller.document?.numPages ?? 1}
                  onFiles={(page) => run(() => addPagesFromFiles({ after: page }))}
                  onBlank={(page) => run(() => addBlankPage({ after: page }))}
                />
              </div>
            )}

            {side === "remove" && (
              <>
                <TabList size="small" selectedValue={mode} onTabSelect={(_, d) => setMode(d.value as RemoveMode)} className="organize-modes">
                  <Tab value="pages">Remove pages</Tab>
                  <Tab value="split">Split into files</Tab>
                </TabList>
                {mode === "pages" ? (
                  <Field
                    label="Pages to remove"
                    validationState={removeError ? "error" : "none"}
                    validationMessage={
                      removeError ?? (removing.size ? `Removes ${removing.size} of ${total} pages; ${total - removing.size === 1 ? "1 stays" : `${total - removing.size} stay`}.` : "Type pages like 3 or 2-5, or click them below.")
                    }
                  >
                    <Input value={removeText} onChange={(_, d) => setRemoveText(d.value)} placeholder="For example 2-4, 7" spellCheck={false} />
                  </Field>
                ) : (
                  <Field
                    label="Split after pages"
                    validationState={cutError ? "error" : "none"}
                    validationMessage={
                      cutError ?? (cuts.length ? `${parts.length} files: ${listParts(parts)}.` : "Type where to cut, like 3 or 3, 7, or click between the pages below.")
                    }
                  >
                    <Input value={cutText} onChange={(_, d) => setCutText(d.value)} placeholder="For example 3, 7" spellCheck={false} disabled={total < 2} />
                  </Field>
                )}
                <div className={`organize-preview${mode === "split" ? " split" : ""}`} aria-label="Preview">
                  {mode === "pages"
                    ? pages.map((page) => (
                        <PreviewPage
                          key={page}
                          page={page}
                          marked={removing.has(page)}
                          onClick={() => toggleRemoved(page)}
                          label={`Page ${page}${removing.has(page) ? ", to be removed" : ""}`}
                        />
                      ))
                    : pages.map((page) => (
                        <div className="preview-slot" key={page}>
                          <PreviewPage
                            page={page}
                            part={cutError ? undefined : partOf(page)}
                            onClick={() => page < total && toggleCut(page)}
                            label={page < total ? `Page ${page}: cut after it` : `Page ${page}`}
                          />
                          {page < total && (
                            <button
                              type="button"
                              className={`cut-toggle${cuts.includes(page) ? " on" : ""}`}
                              onClick={() => toggleCut(page)}
                              aria-pressed={cuts.includes(page)}
                              aria-label={`Cut after page ${page}`}
                              title={`Cut after page ${page}`}
                            >
                              <Cut20Regular />
                            </button>
                          )}
                        </div>
                      ))}
                </div>
              </>
            )}
          </DialogContent>
          <DialogActions>
            {side === "remove" && mode === "pages" && (
              <Button appearance="primary" disabled={!!removeError || removing.size === 0} onClick={() => run(() => removePages([...removing].map((p) => p - 1)))}>
                {removing.size === 1 ? "Remove 1 page" : `Remove ${removing.size || ""} pages`.replace("  ", " ")}
              </Button>
            )}
            {side === "remove" && mode === "split" && (
              <Button appearance="primary" disabled={!!cutError || cuts.length === 0} onClick={() => run(() => splitDocument(parts))}>
                {cuts.length ? `Split into ${parts.length} files…` : "Split…"}
              </Button>
            )}
            <Button appearance="secondary" onClick={close}>
              Cancel
            </Button>
          </DialogActions>
        </DialogBody>
      </DialogSurface>
    </Dialog>
  );
}
