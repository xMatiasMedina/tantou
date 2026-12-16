// What the assistant may do to the open document. Every change lands as an
// ordinary unsaved edit (undo with Ctrl+Z, nothing is written until Save),
// exactly as if the user had made it with the toolbar.
import { addBlankPage, changeDocument, controller, deletePage, documentReady, replaceText, rotatePage } from "../actions";
import { backend, errorMessage, fontFile, type AiToolCall, type EditOp, type FontInfo } from "../backend";
import { loadFontFace } from "../pdf/render";
import { newId, useStore } from "../store";
import { focusDocument } from "../tabs";
import { documentPages, findText } from "./documentText";
import { fillField, listFields } from "./formFields";
import { findDocument, labelOf, samePath } from "./openDocuments";
import { TOOL_DEFS } from "./toolDefs";
import { readWebPage, searchWeb, type WebPage } from "./web";

export { TOOL_DEFS } from "./toolDefs";

/** The tools for a subscription provider: Claude brings its own web search. */
export const toolsFor = (provider: string | undefined) => (provider === "claude" ? TOOL_DEFS.filter((t) => t.name !== "web_search") : TOOL_DEFS);

/** What a tool call did: `data` goes back to the model, `summary` is shown to the user. */
export interface ToolOutcome {
  summary: string;
  data: unknown;
  failed?: boolean;
}

class ToolError extends Error {}

const MAX_READ_CHARS = 60_000;
const TEXT_LIMIT = 4000;
/** Average Helvetica glyph width as a share of the font size, for wrapping. */
const AVERAGE_GLYPH = 0.5;
const PAGE_MARGIN = 24;

/** Tools that don't touch the focused document. */
const ANY_FOCUS = new Set(["read_pages", "find_text", "switch_document", "list_fonts", "download_font", "web_search", "read_web_page"]);
/** Tools that only read from the web: they don't wait for other chats' changes. */
const ONLINE = new Set(["web_search", "read_web_page"]);

/** The answer a tool call belongs to: the PDF it works on, and whether the user stopped it. */
export interface ToolRun {
  target: { path: string };
  stopped: boolean;
}

let queue: Promise<unknown> = Promise.resolve();

/**
 * Runs one tool call; never throws (failures go back to the model as data).
 * One at a time: several chats can be answering, and they share the focused document.
 */
export function runTool(call: AiToolCall, run: ToolRun): Promise<ToolOutcome> {
  if (ONLINE.has(call.name)) return execute(call, run);
  const outcome = queue.then(() => execute(call, run));
  queue = outcome;
  return outcome;
}

/** Keeps a change meant for one PDF from landing in another the user has focused meanwhile. */
function checkFocus(target: { path: string }): void {
  const path = useStore.getState().doc?.path;
  if (!path) throw new ToolError("no document is open any more.");
  if (!samePath(path, target.path)) {
    throw new ToolError(`the user is now looking at "${labelOf(path)}", not "${labelOf(target.path)}". Call switch_document first, with the PDF you mean.`);
  }
}

async function execute(call: AiToolCall, run: ToolRun): Promise<ToolOutcome> {
  const { target } = run;
  try {
    await documentReady();
    if (run.stopped) throw new ToolError("the user stopped the reply.");
    if (!ANY_FOCUS.has(call.name)) checkFocus(target);
    const args = parseArguments(call.arguments);
    switch (call.name) {
      case "read_pages":
        return await readPages(int(args.from, "from"), int(args.to, "to"), documentPath(args.document, target));
      case "find_text":
        return await find(str(args.query, "query"), documentPath(args.document, target));
      case "switch_document":
        return await switchDocument(str(args.document, "document"), target);
      case "web_search":
        return await webSearch(str(args.query, "query"));
      case "read_web_page":
        return await webPage(str(args.url, "url"), args.from === undefined || args.from === null ? 0 : int(args.from, "from"));
      case "add_text":
        return await addText(args);
      case "replace_text":
        return await replace(args);
      case "list_fonts":
        return await listFonts(args.query);
      case "download_font":
        return await downloadFont(str(args.family, "family"));
      case "inspect_document":
        return await inspect(args.page);
      case "change_font":
        return await changeFont(args);
      case "add_image":
        return await addImage(args);
      case "remove_image":
        return await removeImage(args);
      case "change_color":
        return await changeColor(args);
      case "set_page_background":
        return await pageBackground(args);
      case "list_form_fields":
        return await listFormFields();
      case "fill_form_field":
        return await fillFormField(str(args.name, "name"), args.value);
      case "add_blank_page":
        return await blankPage(args.position);
      case "rotate_page":
        return await rotate(int(args.page, "page"), int(args.degrees, "degrees"));
      case "delete_page":
        return await remove(int(args.page, "page"));
      case "go_to_page":
        return show(int(args.page, "page"));
      default:
        throw new ToolError(`There is no tool called ${call.name}.`);
    }
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    return { summary: `Couldn't ${verb(call.name)}: ${message}`, data: { ok: false, error: message }, failed: true };
  }
}

function verb(name: string): string {
  return name === "web_search" ? "search the web" : name === "read_web_page" ? "read the web page" : name.replace(/_/g, " ");
}

function parseArguments(text: string): Record<string, unknown> {
  if (!text.trim()) return {};
  try {
    const value: unknown = JSON.parse(text);
    if (value && typeof value === "object" && !Array.isArray(value)) return value as Record<string, unknown>;
  } catch {
    // Reported below.
  }
  throw new ToolError("the arguments were not a JSON object.");
}

function int(value: unknown, name: string): number {
  const n = typeof value === "string" ? Number(value) : value;
  if (typeof n !== "number" || !Number.isFinite(n)) throw new ToolError(`"${name}" must be a number.`);
  return Math.round(n);
}

function num(value: unknown, name: string): number {
  const n = typeof value === "string" ? Number(value) : value;
  if (typeof n !== "number" || !Number.isFinite(n)) throw new ToolError(`"${name}" must be a number.`);
  return n;
}

function str(value: unknown, name: string): string {
  if (typeof value !== "string" || !value.trim()) throw new ToolError(`"${name}" must be some text.`);
  return value;
}

function pageCount(): number {
  return controller.document?.numPages ?? 0;
}

function checkPage(n: number): number {
  const count = pageCount();
  if (n < 1 || n > count) throw new ToolError(`page ${n} doesn't exist (the document has ${count} pages).`);
  return n;
}

/** The open PDF a tool was told to read; the one the answer works on when it names none. */
function documentPath(name: unknown, target: { path: string }): string {
  return typeof name === "string" && name.trim() ? findDocument(name).path : target.path;
}

/** Names a PDF in a summary, unless it is the focused one. */
const naming = (word: string, path: string) => (samePath(path, useStore.getState().doc?.path) ? "" : ` ${word} ${labelOf(path)}`);

async function pagesOf(path: string) {
  try {
    return await documentPages(path);
  } catch (error) {
    const locked = (error as { name?: string })?.name === "PasswordException";
    throw new ToolError(locked ? `"${labelOf(path)}" needs a password. Use switch_document so the user can type it.` : `"${labelOf(path)}" couldn't be read: ${errorMessage(error)}`);
  }
}

async function switchDocument(name: string, target: { path: string }): Promise<ToolOutcome> {
  const { path, label } = findDocument(name);
  if (!(await focusDocument(path))) throw new ToolError(`the user kept the current PDF in focus instead of "${label}".`);
  target.path = useStore.getState().doc?.path ?? path;
  return { summary: `Switched to ${label}`, data: { ok: true, document: label, pageCount: pageCount() } };
}

async function readPages(from: number, to: number, path: string): Promise<ToolOutcome> {
  const all = await pagesOf(path);
  const count = all.length;
  const first = Math.max(1, Math.min(from, to));
  const last = Math.min(count, Math.max(from, to));
  if (first > last) throw new ToolError(`the document has ${count} pages.`);
  const pages = all.filter((p) => p.page >= first && p.page <= last);
  let budget = MAX_READ_CHARS;
  const out: { page: number; text: string }[] = [];
  for (const p of pages) {
    if (budget <= 0) break;
    const text = p.text.slice(0, budget);
    budget -= text.length;
    out.push({ page: p.page, text: text || "(no text on this page: it may be a scanned image)" });
  }
  const lastRead = out.at(-1)?.page ?? first;
  const range = first === lastRead ? `page ${first}` : `pages ${first}–${lastRead}`;
  return { summary: `Read ${range}${naming("of", path)}`, data: { document: labelOf(path), pageCount: count, pages: out, truncated: lastRead < last } };
}

async function find(query: string, path: string): Promise<ToolOutcome> {
  await pagesOf(path);
  const matches = await findText(query, path);
  const pages = [...new Set(matches.map((m) => m.page))];
  const where = pages.length ? ` (${pages.length === 1 ? "page" : "pages"} ${pages.slice(0, 6).join(", ")})` : "";
  return { summary: `Searched${naming("in", path)} for "${query}": ${matches.length === 1 ? "1 match" : `${matches.length} matches`}${where}`, data: { document: labelOf(path), matches } };
}

async function webSearch(query: string): Promise<ToolOutcome> {
  let results;
  try {
    results = await searchWeb(query);
  } catch (error) {
    throw new ToolError(errorMessage(error));
  }
  return { summary: `Searched the web for "${query}"`, data: { results } };
}

/** The page read last, so its next part doesn't load it again. */
let lastPage: { address: string; page: WebPage } | null = null;
const MAX_PAGE_CHARS = 30_000;

async function webPage(address: string, from: number): Promise<ToolOutcome> {
  const start = Math.max(0, from);
  let page = start && lastPage?.address === address ? lastPage.page : null;
  if (!page) {
    try {
      page = await readWebPage(address);
    } catch (error) {
      throw new ToolError(errorMessage(error));
    }
    lastPage = { address, page };
  }
  const end = Math.min(page.text.length, start + MAX_PAGE_CHARS);
  const host = new URL(page.url).hostname.replace(/^www\./, "");
  return {
    summary: `Read ${page.title ? `"${shorten(page.title)}" on ${host}` : host}`,
    data: { url: page.url, title: page.title, text: page.text.slice(start, end), ...(end < page.text.length ? { next: end } : {}), ...(start ? {} : { links: page.links }) },
  };
}

/** Breaks lines that would run past the right edge of the page at word boundaries. */
function wrap(text: string, maxChars: number): string {
  return text
    .split("\n")
    .map((line) => {
      if (line.length <= maxChars) return line;
      const out: string[] = [];
      let current = "";
      for (const word of line.split(/(\s+)/)) {
        if ((current + word).trimEnd().length > maxChars && current.trim()) {
          out.push(current.trimEnd());
          current = word.trimStart();
        } else {
          current += word;
        }
      }
      if (current.trim()) out.push(current.trimEnd());
      return out.join("\n");
    })
    .join("\n");
}

async function addText(args: Record<string, unknown>): Promise<ToolOutcome> {
  const n = checkPage(int(args.page, "page"));
  const text = str(args.text, "text").slice(0, TEXT_LIMIT);
  const fontSize = Math.min(96, Math.max(6, args.fontSize === undefined ? 12 : num(args.fontSize, "fontSize")));
  const color = typeof args.color === "string" && /^#[0-9a-f]{6}$/i.test(args.color) ? args.color.toLowerCase() : "#000000";
  const pageText = (await documentPages())[n - 1];
  const width = pageText?.width ?? 612;
  const height = pageText?.height ?? 792;
  const x = Math.min(Math.max(num(args.x, "x"), 0), Math.max(0, width - PAGE_MARGIN));
  const y = Math.min(Math.max(num(args.y, "y"), 0), Math.max(0, height - fontSize));
  const maxChars = Math.max(8, Math.floor((width - x - PAGE_MARGIN) / (fontSize * AVERAGE_GLYPH)));
  const font = await chosenFont(args, text);
  if (font) await loadFontFace(font);
  const id = newId();
  useStore.getState().addItem({ id, kind: "text", page: n - 1, x, y, text: wrap(text, maxChars), fontSize, color, ...(font ? { font } : {}) }, false);
  controller.goToPage(n);
  return { summary: `Added "${shorten(text)}" on page ${n}`, data: { ok: true, page: n, x, y } };
}

function shorten(text: string): string {
  const line = text.replace(/\s*\n\s*/g, " ");
  return line.length > 40 ? `${line.slice(0, 40)}…` : line;
}

async function listFormFields(): Promise<ToolOutcome> {
  const { fields, truncated } = await listFields();
  return { summary: `Listed ${fields.length === 1 ? "1 form field" : `${fields.length} form fields`}`, data: { fields, truncated } };
}

async function fillFormField(name: string, raw: unknown): Promise<ToolOutcome> {
  let value: string;
  if (typeof raw === "string") value = raw;
  else if (typeof raw === "boolean") value = raw ? "yes" : "no";
  else if (typeof raw === "number" && Number.isFinite(raw)) value = String(raw);
  else throw new ToolError('"value" must be some text.');
  const { field, page } = await fillField(name, value.slice(0, TEXT_LIMIT));
  controller.goToPage(page);
  const shown = typeof field.value === "boolean" ? (field.value ? "checked" : "unchecked") : Array.isArray(field.value) ? field.value.join(", ") : (field.value ?? "");
  return { summary: `Filled "${field.name}" with "${shorten(shown)}"`, data: { ok: true, field } };
}

async function blankPage(position: unknown): Promise<ToolOutcome> {
  const at = position === "start" ? "start" : "end";
  const added = await addBlankPage(at);
  if (!added) throw new ToolError("the page couldn't be added.");
  return { summary: `Added a blank page at the ${at}`, data: { ok: true, pageCount: pageCount() } };
}

/** The font add_text or replace_text asked for, checked against `text`; undefined when none was asked. */
async function chosenFont(args: Record<string, unknown>, text: string): Promise<FontInfo | undefined> {
  if (typeof args.font !== "string" || !args.font.trim()) return undefined;
  const family = args.font.trim();
  const font = await backend.fontsPick(text, family, args.bold === true, args.italic === true);
  if (font) return font;
  const known = await backend.fontsList(family);
  throw new ToolError(
    known.length
      ? `the font ${family} doesn't have every character of "${shorten(text)}". Pick another with list_fonts.`
      : `the font ${family} isn't installed. Check list_fonts, or get it with download_font if it's a Google font.`,
  );
}

/** A family name from a PDF font name such as "TimesNewRomanPS-BoldMT". */
function familyFromPdfName(name: string): { family: string; bold: boolean; italic: boolean } {
  const base = name.split(/[-,]/)[0].replace(/(PSMT|PS|MT)$/, "");
  return {
    family: base.replace(/([a-z])([A-Z])/g, "$1 $2"),
    bold: /bold|black|heavy/i.test(name),
    italic: /italic|oblique/i.test(name),
  };
}

async function replace(args: Record<string, unknown>): Promise<ToolOutcome> {
  const find = str(args.find, "find");
  if (typeof args.replace !== "string") throw new ToolError('"replace" must be some text (or "" to delete).');
  const newText = args.replace;
  const n = args.page === undefined || args.page === null ? null : checkPage(int(args.page, "page"));
  const pageIndex = n === null ? undefined : n - 1;
  const where = n === null ? "" : ` on page ${n}`;
  const done = (font?: FontInfo) => {
    const how = font ? ` (in ${font.family})` : "";
    return {
      summary: newText ? `Replaced "${find}" with "${newText}"${where}${how}` : `Deleted "${find}"${where}`,
      data: { ok: true, ...(font ? { font: font.family } : {}) },
    };
  };
  const asked = await chosenFont(args, newText || find);
  if (asked) {
    await replaceText(find, newText, pageIndex, asked);
    return done(asked);
  }
  try {
    await replaceText(find, newText, pageIndex);
    return done();
  } catch (error) {
    // The PDF's font lacks letters: redraw in the closest installed font.
    const missing = /its font \((.+?)\) doesn't have all the letters/.exec(errorMessage(error));
    if (!missing) throw error;
    const like = familyFromPdfName(missing[1].split(", ")[0]);
    const font = (await backend.fontsPick(newText, like.family, like.bold, like.italic).catch(() => null)) ?? (await backend.fontsPick(newText).catch(() => null));
    if (!font) throw error;
    await replaceText(find, newText, pageIndex, font);
    return done(font);
  }
}

/** An optional page number as a 0-based index (undefined = every page). */
function optionalPage(value: unknown): number | undefined {
  return value === undefined || value === null ? undefined : checkPage(int(value, "page")) - 1;
}

function rgb(value: unknown, name: string): [number, number, number] {
  const text = typeof value === "string" ? value.trim() : "";
  const m = /^#?([0-9a-f]{6}|[0-9a-f]{3})$/i.exec(text);
  if (!m) throw new ToolError(`"${name}" must be a hex colour such as #1f3a93.`);
  const hex = m[1].length === 3 ? [...m[1]].map((c) => c + c).join("") : m[1];
  return [0, 2, 4].map((i) => Math.round((parseInt(hex.slice(i, i + 2), 16) / 255) * 1000) / 1000) as [number, number, number];
}

const where = (pageIndex: number | undefined) => (pageIndex === undefined ? "" : ` on page ${pageIndex + 1}`);

/** Runs engine edits on what is already in the PDF; reports the engine's reason on failure. */
async function change(label: string, ops: EditOp[]): Promise<void> {
  try {
    await changeDocument(label, ops);
  } catch (error) {
    throw new ToolError(errorMessage(error));
  }
}

async function inspect(page: unknown): Promise<ToolOutcome> {
  const pageIndex = optionalPage(page);
  const found = await backend.documentInventory(pageIndex);
  const sizes = await documentPages();
  const images = found.images.slice(0, 200).map((im) => {
    const height = sizes[im.pageIndex]?.height ?? 792;
    const [x0, y0, x1, y1] = im.rect;
    const r = (v: number) => Math.round(v * 10) / 10;
    return { page: im.pageIndex + 1, index: im.index, x: r(x0), y: r(height - y1), width: r(x1 - x0), height: r(y1 - y0), pixels: `${im.pixelWidth}×${im.pixelHeight}` };
  });
  const parts = [`${found.images.length === 1 ? "1 image" : `${found.images.length} images`}`, `${found.colors.length} colours`, `${found.fonts.length === 1 ? "1 font" : `${found.fonts.length} fonts`}`];
  return {
    summary: `Looked at ${pageIndex === undefined ? "the document" : `page ${pageIndex + 1}`}: ${parts.join(", ")}`,
    data: { images, unsavedImages: unsavedImages(pageIndex), colors: found.colors.slice(0, 60), fonts: found.fonts.slice(0, 60) },
  };
}

/** Images added in this session and not yet saved into the PDF. */
function unsavedImages(pageIndex?: number) {
  const r = (v: number) => Math.round(v);
  return useStore
    .getState()
    .items.filter((it) => it.kind === "image" && (pageIndex === undefined || it.page === pageIndex))
    .map((it) => (it.kind === "image" ? { id: it.id, page: it.page + 1, x: r(it.x), y: r(it.y), width: r(it.w), height: r(it.h) } : null));
}

async function changeFont(args: Record<string, unknown>): Promise<ToolOutcome> {
  const pageIndex = optionalPage(args.page);
  const only = typeof args.only === "string" && args.only.trim() ? args.only.trim() : undefined;
  const pages = await documentPages();
  const sample = (pageIndex === undefined ? pages : [pages[pageIndex]]).map((p) => p?.text ?? "").join(" ").replace(/\s+/g, "").slice(0, 4000);
  const font = await chosenFont({ ...args, font: str(args.font, "font") }, sample || "Aa");
  if (!font) throw new ToolError('"font" is needed.');
  await change("Changing the font…", [{ kind: "restyleText", pageIndex, only, font: fontFile(font) }]);
  const which = only ? `text in ${only}` : "the text";
  return { summary: `Changed ${which}${where(pageIndex)} to ${font.family} ${font.style}`, data: { ok: true, font: font.family, style: font.style } };
}

/** Turns any image the window can show into a PNG data URL, with its size. */
async function toPng(data: Uint8Array): Promise<{ src: string; width: number; height: number }> {
  const url = URL.createObjectURL(new Blob([data as BlobPart]));
  try {
    const img = new Image();
    await new Promise<void>((resolve, reject) => {
      img.onload = () => resolve();
      img.onerror = () => reject(new ToolError("that file isn't an image this app can read."));
      img.src = url;
    });
    const scale = Math.min(1, 4000 / Math.max(img.naturalWidth || 1, img.naturalHeight || 1));
    const canvas = document.createElement("canvas");
    canvas.width = Math.max(1, Math.round((img.naturalWidth || 300) * scale));
    canvas.height = Math.max(1, Math.round((img.naturalHeight || 150) * scale));
    const ctx = canvas.getContext("2d");
    if (!ctx) throw new ToolError("the image couldn't be drawn.");
    ctx.drawImage(img, 0, 0, canvas.width, canvas.height);
    return { src: canvas.toDataURL("image/png"), width: canvas.width, height: canvas.height };
  } finally {
    URL.revokeObjectURL(url);
  }
}

async function addImage(args: Record<string, unknown>): Promise<ToolOutcome> {
  const n = checkPage(int(args.page, "page"));
  const source = str(args.source, "source");
  let data: Uint8Array;
  try {
    data = await backend.imageFetch(source);
  } catch (error) {
    throw new ToolError(errorMessage(error));
  }
  const png = await toPng(data);
  const size = (await documentPages())[n - 1];
  const pageWidth = size?.width ?? 612;
  const pageHeight = size?.height ?? 792;
  const ratio = png.height / png.width;
  let w = args.width === undefined ? NaN : num(args.width, "width");
  let h = args.height === undefined ? NaN : num(args.height, "height");
  if (Number.isNaN(w) && Number.isNaN(h)) w = Math.min(200, pageWidth - 2 * PAGE_MARGIN);
  if (Number.isNaN(w)) w = h / ratio;
  if (Number.isNaN(h)) h = w * ratio;
  w = Math.max(4, Math.min(w, pageWidth));
  h = Math.max(4, Math.min(h, pageHeight));
  const x = Math.min(Math.max(args.x === undefined ? (pageWidth - w) / 2 : num(args.x, "x"), 0), Math.max(0, pageWidth - w));
  const y = Math.min(Math.max(args.y === undefined ? (pageHeight - h) / 2 : num(args.y, "y"), 0), Math.max(0, pageHeight - h));
  useStore.getState().addItem({ id: newId(), kind: "image", page: n - 1, x, y, w, h, src: png.src }, false);
  controller.goToPage(n);
  const r = (v: number) => Math.round(v);
  return { summary: `Added an image on page ${n}`, data: { ok: true, page: n, x: r(x), y: r(y), width: r(w), height: r(h) } };
}

async function removeImage(args: Record<string, unknown>): Promise<ToolOutcome> {
  if (typeof args.id === "string") {
    const item = useStore.getState().items.find((it) => it.id === args.id && it.kind === "image");
    if (!item) throw new ToolError(`there is no unsaved image ${args.id}.`);
    useStore.getState().removeItem(item.id);
    return { summary: `Removed the image added on page ${item.page + 1}`, data: { ok: true } };
  }
  const n = checkPage(int(args.page, "page"));
  const index = int(args.index, "index");
  await change("Removing the image…", [{ kind: "removeImage", pageIndex: n - 1, index }]);
  return { summary: `Removed image ${index} on page ${n}`, data: { ok: true, note: "Image indexes on this page have moved down by one." } };
}

async function changeColor(args: Record<string, unknown>): Promise<ToolOutcome> {
  const from = rgb(args.from, "from");
  const to = rgb(args.to, "to");
  const pageIndex = optionalPage(args.page);
  const target = args.target === "fill" || args.target === "stroke" ? args.target : "all";
  const tolerance = args.tolerance === undefined ? undefined : Math.min(1, Math.max(0, num(args.tolerance, "tolerance")));
  await change("Changing colours…", [{ kind: "swapColor", pageIndex, from, to, target, ...(tolerance === undefined ? {} : { tolerance }) }]);
  return { summary: `Changed ${String(args.from)} to ${String(args.to)}${where(pageIndex)}`, data: { ok: true } };
}

async function pageBackground(args: Record<string, unknown>): Promise<ToolOutcome> {
  const color = rgb(args.color, "color");
  const pageIndex = optionalPage(args.page);
  await change("Painting the background…", [{ kind: "pageBackground", pageIndex, color }]);
  return { summary: `Painted the background ${String(args.color)}${pageIndex === undefined ? " on every page" : where(pageIndex)}`, data: { ok: true } };
}

async function listFonts(query: unknown): Promise<ToolOutcome> {
  const faces = await backend.fontsList(typeof query === "string" ? query : undefined);
  const families = new Map<string, { styles: string[]; downloaded: boolean }>();
  for (const f of faces) {
    const entry = families.get(f.family) ?? { styles: [], downloaded: f.source === "downloaded" };
    if (!entry.styles.includes(f.style)) entry.styles.push(f.style);
    families.set(f.family, entry);
  }
  const list = [...families].map(([family, e]) => ({ family, styles: e.styles, ...(e.downloaded ? { downloaded: true } : {}) }));
  return {
    summary: `Listed ${list.length === 1 ? "1 font" : `${list.length} fonts`}`,
    data: { fonts: list.slice(0, 300), ...(list.length > 300 ? { truncated: true } : {}) },
  };
}

async function downloadFont(family: string): Promise<ToolOutcome> {
  const faces = await backend.fontsDownload(family);
  const name = faces[0]?.family ?? family;
  return { summary: `Downloaded the font ${name}`, data: { ok: true, family: name, styles: faces.map((f) => f.style) } };
}

async function rotate(n: number, degrees: number): Promise<ToolOutcome> {
  checkPage(n);
  if (![90, 180, 270].includes(degrees)) throw new ToolError("degrees must be 90, 180 or 270.");
  await rotatePage(n - 1, degrees);
  return { summary: `Rotated page ${n}`, data: { ok: true } };
}

async function remove(n: number): Promise<ToolOutcome> {
  checkPage(n);
  if (pageCount() <= 1) throw new ToolError("a PDF needs at least one page.");
  await deletePage(n - 1);
  return { summary: `Deleted page ${n}`, data: { ok: true, pageCount: pageCount() } };
}

function show(n: number): ToolOutcome {
  checkPage(n);
  controller.goToPage(n);
  return { summary: `Showed page ${n}`, data: { ok: true } };
}
