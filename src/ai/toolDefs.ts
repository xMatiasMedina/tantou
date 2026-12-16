// The tools the assistant offers the model, as JSON Schema. Pure data (no
// imports beyond types) so the same definitions can be replayed outside the app.
import type { AiToolDef } from "../backend";

const page = { type: "integer", description: "Page number, starting at 1." };

export const TOOL_DEFS: AiToolDef[] = [
  {
    name: "read_pages",
    description: "Returns the text of a range of pages. Use it for pages whose text is not in the conversation yet.",
    parameters: {
      type: "object",
      properties: { from: page, to: { type: "integer", description: "Last page to read (inclusive)." }, document: { type: "string", description: "Name of another open PDF. Leave out for the one in focus." } },
      required: ["from", "to"],
    },
  },
  {
    name: "find_text",
    description:
      "Finds a word or phrase in the document. Returns each match's page and box (x, y = top-left corner, width, height) in points from the page's top-left corner. Use it to place text next to a label.",
    parameters: { type: "object", properties: { query: { type: "string" }, document: { type: "string", description: "Name of another open PDF. Leave out for the one in focus." } }, required: ["query"] },
  },
  {
    name: "switch_document",
    description:
      "Puts another open PDF in focus, so the tools that change, inspect or show a document work on it. If the PDF in focus has unsaved changes, the user is asked to save them first and may cancel.",
    parameters: { type: "object", properties: { document: { type: "string", description: "Name of the open PDF." } }, required: ["document"] },
  },
  {
    name: "web_search",
    description: "Searches the web. Returns titles, addresses and short snippets; read the promising ones with read_web_page before relying on them.",
    parameters: { type: "object", properties: { query: { type: "string" } }, required: ["query"] },
  },
  {
    name: "read_web_page",
    description: "Returns the text and links of a public web page or an online PDF. Long pages come in parts: pass the next value back as from to go on.",
    parameters: {
      type: "object",
      properties: { url: { type: "string", description: "Full address, such as https://example.com/page." }, from: { type: "integer", description: "Where to start, from an earlier answer's next. Leave out for the beginning." } },
      required: ["url"],
    },
  },
  {
    name: "add_text",
    description:
      "Adds a text box to a page as an unsaved edit the user can move, change or undo. x, y is the box's top-left corner in points from the page's top-left corner. Lines break at \\n; long lines wrap to the page.",
    parameters: {
      type: "object",
      properties: {
        page,
        x: { type: "number" },
        y: { type: "number" },
        text: { type: "string" },
        fontSize: { type: "number", description: "Points, default 12." },
        color: { type: "string", description: "Hex colour such as #000000 (default) or #1f3a93." },
        font: { type: "string", description: "Font family, such as Arial, Yu Gothic or a downloaded Google font. See list_fonts." },
        bold: { type: "boolean" },
        italic: { type: "boolean" },
      },
      required: ["page", "x", "y", "text"],
    },
  },
  {
    name: "replace_text",
    description:
      "Changes words already printed in the PDF, keeping their font, size, colour and place (the rest of the line moves to fit). Case-sensitive; replace a word or short phrase exactly as find_text shows it. Leave out page to change it on every page. Use replace \"\" to delete the words. When the PDF's own font lacks a letter of the new text, the words are redrawn in the closest installed font. Give font to choose the font yourself.",
    parameters: {
      type: "object",
      properties: {
        page: { type: "integer", description: "Page number, starting at 1. Leave out for every page." },
        find: { type: "string" },
        replace: { type: "string" },
        font: { type: "string", description: "Draw the new words in this font instead (the old ones are taken out). Font family, such as Arial, Yu Gothic or a downloaded Google font. See list_fonts." },
        bold: { type: "boolean" },
        italic: { type: "boolean" },
      },
      required: ["find", "replace"],
    },
  },
  {
    name: "inspect_document",
    description:
      "Lists what a page (or the whole document) is made of: its images (page, index, position and size in points from the page's top-left corner), the colours it paints with (how much text and shapes use each) and the fonts of its text. Use it before changing images, colours or fonts.",
    parameters: { type: "object", properties: { page: { ...page, description: "Page number from 1; leave out for the whole document." } } },
  },
  {
    name: "change_font",
    description:
      "Draws the text already in the PDF again in another font, at the same place, size and colour. Leave out page for every page; give only (part of a PDF font name from inspect_document) to change just the text in that font, such as headings.",
    parameters: {
      type: "object",
      properties: {
        font: { type: "string", description: "Font family, installed or downloaded (list_fonts, download_font)." },
        bold: { type: "boolean" },
        italic: { type: "boolean" },
        page: { ...page, description: "Page number from 1; leave out for every page." },
        only: { type: "string" },
      },
      required: ["font"],
    },
  },
  {
    name: "add_image",
    description:
      "Adds a picture to a page as an unsaved edit the user can move, resize or undo. source is a file path on this computer or an http(s) address of an image (PNG, JPEG, GIF, WebP, BMP, SVG). x, y is its top-left corner in points from the page's top-left corner (centred when left out). Give width or height to size it; the other follows its proportions.",
    parameters: {
      type: "object",
      properties: {
        page,
        source: { type: "string" },
        x: { type: "number" },
        y: { type: "number" },
        width: { type: "number" },
        height: { type: "number" },
      },
      required: ["page", "source"],
    },
  },
  {
    name: "remove_image",
    description:
      "Takes an image off a page: page and index from inspect_document's images (after removing one, the later indexes on that page go down by one), or id from its unsavedImages for one added in this session.",
    parameters: { type: "object", properties: { page, index: { type: "integer" }, id: { type: "string" } } },
  },
  {
    name: "change_color",
    description:
      "Repaints everything painted in one colour with another: text, shapes, lines and backgrounds drawn by the PDF (not photos). Use the colours inspect_document lists. Leave out page for every page. target fill = text and filled shapes, stroke = lines and outlines, all (default) = both. tolerance (0–1, default 0.02) also catches near colours. Black also covers text drawn with no colour set.",
    parameters: {
      type: "object",
      properties: {
        from: { type: "string", description: "Hex colour, such as #000000." },
        to: { type: "string", description: "Hex colour." },
        page: { ...page, description: "Page number from 1; leave out for every page." },
        target: { type: "string", enum: ["all", "fill", "stroke"] },
        tolerance: { type: "number" },
      },
      required: ["from", "to"],
    },
  },
  {
    name: "set_page_background",
    description: "Paints a page's background in a colour, under everything on it. Leave out page for every page. For a dark theme, combine it with change_color to make dark text light.",
    parameters: {
      type: "object",
      properties: { color: { type: "string", description: "Hex colour." }, page: { ...page, description: "Page number from 1; leave out for every page." } },
      required: ["color"],
    },
  },
  {
    name: "list_fonts",
    description: "Lists the fonts you can write with: the ones installed in Windows and the ones downloaded before. Returns families and their styles.",
    parameters: { type: "object", properties: { query: { type: "string", description: "Part of a family name to filter by." } } },
  },
  {
    name: "download_font",
    description: "Downloads a free font family from Google Fonts (for example Roboto, Lora, Noto Serif JP, Playfair Display) so add_text and replace_text can use it.",
    parameters: { type: "object", properties: { family: { type: "string" } }, required: ["family"] },
  },
  {
    name: "list_form_fields",
    description: "Lists the PDF's fillable form fields: name, type, pages, current value, and the options of radio buttons and choice lists.",
    parameters: { type: "object", properties: {} },
  },
  {
    name: "fill_form_field",
    description:
      'Fills one form field as if the user typed into it. Text fields take any text; checkboxes "yes" or "no"; radio buttons and choice lists one of their options.',
    parameters: {
      type: "object",
      properties: { name: { type: "string", description: "The field's name, from list_form_fields." }, value: { type: "string" } },
      required: ["name", "value"],
    },
  },
  {
    name: "add_blank_page",
    description: "Adds one blank page shaped like the page next to it, at the start or the end of the document.",
    parameters: { type: "object", properties: { position: { type: "string", enum: ["start", "end"] } }, required: ["position"] },
  },
  {
    name: "rotate_page",
    description: "Rotates one page clockwise.",
    parameters: { type: "object", properties: { page, degrees: { type: "integer", enum: [90, 180, 270] } }, required: ["page", "degrees"] },
  },
  {
    name: "delete_page",
    description: "Deletes one page. Only when the user clearly asked for it.",
    parameters: { type: "object", properties: { page }, required: ["page"] },
  },
  {
    name: "go_to_page",
    description: "Scrolls the viewer to a page so the user sees it.",
    parameters: { type: "object", properties: { page }, required: ["page"] },
  },
];
