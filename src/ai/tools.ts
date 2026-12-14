// What the assistant may do to the open document. Every change lands as an
// ordinary unsaved edit (undo with Ctrl+Z, nothing is written until Save),
// exactly as if the user had made it with the toolbar.
import { addBlankPage, controller, deletePage, replaceText, rotatePage } from "../actions";
import type { AiToolCall } from "../backend";
import { newId, useStore } from "../store";
import { documentPages, findText } from "./documentText";
import { fillField, listFields } from "./formFields";

export { TOOL_DEFS } from "./toolDefs";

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

/** Runs one tool call; never throws (failures go back to the model as data). */
export async function runTool(call: AiToolCall): Promise<ToolOutcome> {
  try {
    const args = parseArguments(call.arguments);
    switch (call.name) {
      case "read_pages":
        return await readPages(int(args.from, "from"), int(args.to, "to"));
      case "find_text":
        return await find(str(args.query, "query"));
      case "add_text":
        return await addText(args);
      case "replace_text":
        return await replace(args);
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
  return name.replace(/_/g, " ");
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

async function readPages(from: number, to: number): Promise<ToolOutcome> {
  const count = pageCount();
  const first = Math.max(1, Math.min(from, to));
  const last = Math.min(count, Math.max(from, to));
  if (first > last) throw new ToolError(`the document has ${count} pages.`);
  const pages = (await documentPages()).filter((p) => p.page >= first && p.page <= last);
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
  return { summary: `Read ${range}`, data: { pages: out, truncated: lastRead < last } };
}

async function find(query: string): Promise<ToolOutcome> {
  const matches = await findText(query);
  const pages = [...new Set(matches.map((m) => m.page))];
  const where = pages.length ? ` (${pages.length === 1 ? "page" : "pages"} ${pages.slice(0, 6).join(", ")})` : "";
  return { summary: `Searched for "${query}": ${matches.length === 1 ? "1 match" : `${matches.length} matches`}${where}`, data: { matches } };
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
  const id = newId();
  useStore.getState().addItem({ id, kind: "text", page: n - 1, x, y, text: wrap(text, maxChars), fontSize, color }, false);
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

async function replace(args: Record<string, unknown>): Promise<ToolOutcome> {
  const find = str(args.find, "find");
  if (typeof args.replace !== "string") throw new ToolError('"replace" must be some text (or "" to delete).');
  const n = args.page === undefined || args.page === null ? null : checkPage(int(args.page, "page"));
  await replaceText(find, args.replace, n === null ? undefined : n - 1);
  const where = n === null ? "" : ` on page ${n}`;
  const summary = args.replace ? `Replaced "${find}" with "${args.replace}"${where}` : `Deleted "${find}"${where}`;
  return { summary, data: { ok: true } };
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
