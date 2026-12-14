// The system prompt: who the assistant is, what it may do, and as much of the
// document's text as fits the model's window. Pure (no app imports), so it can
// be replayed against a real model outside the app.

/** Characters per token, kept low so mixed and Japanese text still fits. */
export const CHARS_PER_TOKEN = 2.5;
/** Share of the context window the document text may use. */
export const DOCUMENT_SHARE = 0.5;
export const DEFAULT_CONTEXT = 32_768;

export interface PromptPage {
  page: number;
  width: number;
  height: number;
  text: string;
}

export interface PromptInput {
  name: string;
  currentPage: number;
  pages: PromptPage[];
  /** Tokens the model accepts, when the service says; a safe default otherwise. */
  contextLength: number | null;
  /** The models don't know the date; "add today's date" needs it. */
  today: Date;
  /** Fillable form fields in the document. */
  formFields: number;
}

export function buildSystemPrompt({ name, currentPage, pages, contextLength, today, formFields }: PromptInput): string {
  let budget = Math.floor((contextLength ?? DEFAULT_CONTEXT) * DOCUMENT_SHARE * CHARS_PER_TOKEN);
  // When everything doesn't fit, the pages nearest the one on screen go first.
  const total = pages.reduce((n, p) => n + p.text.length + 20, 0);
  const ordered = total <= budget ? pages : [...pages].sort((a, b) => Math.abs(a.page - currentPage) - Math.abs(b.page - currentPage));
  const blocks = new Map<number, string>();
  for (const p of ordered) {
    const block = `--- Page ${p.page} ---\n${p.text || "(no text: this page may be a scanned image)"}\n`;
    if (block.length > budget) break;
    budget -= block.length;
    blocks.set(p.page, block);
  }
  const missing = pages.filter((p) => !blocks.has(p.page)).map((p) => p.page);
  const sizes = pages.map((p) => `${p.page}: ${Math.round(p.width)}×${Math.round(p.height)}`).join(", ");
  return [
    `You are the assistant inside 短刀 (Tantou), a PDF viewer on Windows. The user has "${name}" open (${pages.length} pages) and is looking at page ${currentPage}.`,
    `Today is ${longDate(today)} (${isoDate(today)}). When you write a date into the document, match the format it already uses.`,
    "Answer questions about the document from its text below. Mention page numbers when you point at something, like (page 3). Reply in the language the user writes in. Be brief and concrete; use short lists when they help.",
    "You can also change the document with the tools, including words already in it (replace_text). Text can be in any installed font or a free Google font you download (list_fonts, download_font), in any language the font covers. You can also change the font of the existing text (change_font), add and remove pictures (add_image, remove_image), repaint colours (change_color) and page backgrounds (set_page_background): look first with inspect_document. Every change is an unsaved edit: the user sees it at once and keeps it only by saving. Added text undoes with Ctrl+Z; a filled field can be retyped; replaced words and page changes (added, rotated or removed pages) can't be undone one by one, only dropped all together by closing without saving. Never say the file was saved.",
    formFields
      ? `The PDF has ${formFields === 1 ? "1 fillable form field" : `${formFields} fillable form fields`}. To fill a field, call list_form_fields, then fill_form_field; don't put text boxes over fields.`
      : "",
    `Coordinates are points from the top-left corner of a page. To write next to a label, call find_text first and place the text just right of or below the match. Page sizes in points (width×height): ${sizes}.`,
    missing.length ? `The text of pages ${compactRanges(missing)} is not below; call read_pages when you need them.` : "",
    "Document text:",
    [...blocks.entries()]
      .sort(([a], [b]) => a - b)
      .map(([, block]) => block)
      .join("\n"),
  ]
    .filter(Boolean)
    .join("\n\n");
}

function longDate(date: Date): string {
  return date.toLocaleDateString("en-GB", { weekday: "long", day: "numeric", month: "long", year: "numeric" });
}

function isoDate(date: Date): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}

function compactRanges(numbers: number[]): string {
  const parts: string[] = [];
  for (let i = 0; i < numbers.length; i++) {
    let j = i;
    while (j + 1 < numbers.length && numbers[j + 1] === numbers[j] + 1) j++;
    parts.push(i === j ? String(numbers[i]) : `${numbers[i]}–${numbers[j]}`);
    i = j;
  }
  return parts.join(", ");
}
