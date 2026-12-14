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
      properties: { from: page, to: { type: "integer", description: "Last page to read (inclusive)." } },
      required: ["from", "to"],
    },
  },
  {
    name: "find_text",
    description:
      "Finds a word or phrase in the document. Returns each match's page and box (x, y = top-left corner, width, height) in points from the page's top-left corner. Use it to place text next to a label.",
    parameters: { type: "object", properties: { query: { type: "string" } }, required: ["query"] },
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
      },
      required: ["page", "x", "y", "text"],
    },
  },
  {
    name: "replace_text",
    description:
      "Changes words already printed in the PDF, keeping their font, size, colour and place (the rest of the line moves to fit). Case-sensitive; replace a word or short phrase exactly as find_text shows it. Leave out page to change it on every page. Use replace \"\" to delete the words. It fails when the PDF's font lacks a letter of the new text (embedded fonts often carry only the letters the document uses); then say so and offer a text box instead.",
    parameters: {
      type: "object",
      properties: {
        page: { type: "integer", description: "Page number, starting at 1. Leave out for every page." },
        find: { type: "string" },
        replace: { type: "string" },
      },
      required: ["find", "replace"],
    },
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
