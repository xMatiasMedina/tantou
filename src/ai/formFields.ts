// The open document's fillable form fields, for the assistant. Values go into
// pdf.js's annotation storage, the same place typing into a field puts them, so
// the document is marked unsaved and Save writes them into the file.
import type { PDFDocumentProxy } from "pdfjs-dist";
import { controller } from "../actions";
import { useStore } from "../store";

export type FieldType = "text" | "checkbox" | "radio" | "choice";

/** One field as the model sees it. */
export interface FieldInfo {
  name: string;
  type: FieldType;
  /** 1-based pages the field shows on. */
  pages: number[];
  value: string | boolean | string[] | null;
  /** Radio buttons' and choice lists' possible values. */
  options?: string[];
  readOnly?: true;
}

interface Widget {
  id: string;
  page: number;
  /** Checkbox: the value that means "checked". Radio button: this button's value. */
  onValue?: string;
}

interface Field {
  name: string;
  type: FieldType;
  readOnly: boolean;
  fieldValue: unknown;
  options: { exportValue: string; displayValue: string }[];
  multiple: boolean;
  widgets: Widget[];
}

/** The subset of pdf.js widget annotation data used here. */
interface WidgetData {
  subtype?: string;
  id: string;
  fieldName?: string;
  fieldType?: string;
  fieldValue?: unknown;
  readOnly?: boolean;
  checkBox?: boolean;
  radioButton?: boolean;
  pushButton?: boolean;
  exportValue?: string;
  buttonValue?: string;
  options?: { exportValue: string; displayValue: string }[];
  multiSelect?: boolean;
}

interface Storage {
  getValue(key: string, defaultValue: { value: unknown }): { value: unknown };
  setValue(key: string, value: { value: unknown }): void;
}

const MAX_FIELDS = 300;

let cache: { doc: PDFDocumentProxy; fields: Promise<Field[]> } | null = null;

function fields(): Promise<Field[]> {
  const doc = controller.document;
  if (!doc) return Promise.resolve([]);
  if (cache?.doc !== doc) cache = { doc, fields: collect(doc) };
  return cache.fields;
}

async function collect(doc: PDFDocumentProxy): Promise<Field[]> {
  const byName = new Map<string, Field>();
  for (let n = 1; n <= doc.numPages; n++) {
    const page = await doc.getPage(n);
    for (const data of (await page.getAnnotations()) as WidgetData[]) {
      if (data.subtype !== "Widget" || !data.fieldName || data.pushButton) continue;
      const type = typeOf(data);
      if (!type) continue;
      let field = byName.get(data.fieldName);
      if (!field) {
        field = {
          name: data.fieldName,
          type,
          readOnly: !!data.readOnly,
          fieldValue: data.fieldValue,
          options: data.options ?? [],
          multiple: !!data.multiSelect,
          widgets: [],
        };
        byName.set(data.fieldName, field);
      }
      field.widgets.push({ id: data.id, page: n, onValue: type === "checkbox" ? data.exportValue : type === "radio" ? data.buttonValue : undefined });
    }
  }
  return [...byName.values()];
}

function typeOf(data: WidgetData): FieldType | null {
  if (data.fieldType === "Tx") return "text";
  if (data.fieldType === "Ch") return "choice";
  if (data.fieldType === "Btn") return data.checkBox ? "checkbox" : data.radioButton ? "radio" : null;
  return null; // signatures and anything else: not fillable here
}

function storage(): Storage {
  return controller.document!.annotationStorage as unknown as Storage;
}

/** The element pdf.js rendered for a widget, when its page is on screen. */
function element(id: string): HTMLElement | null {
  return document.querySelector(`[data-element-id="${CSS.escape(id)}"]`);
}

function currentValue(field: Field): FieldInfo["value"] {
  const s = storage();
  switch (field.type) {
    case "text":
      return String(s.getValue(field.widgets[0].id, { value: field.fieldValue ?? "" }).value ?? "");
    case "checkbox":
      return field.widgets.some((w) => toChecked(s.getValue(w.id, { value: field.fieldValue === w.onValue }).value));
    case "radio": {
      const on = field.widgets.find((w) => {
        const v = s.getValue(w.id, { value: field.fieldValue === w.onValue }).value;
        return typeof v === "string" ? v === w.onValue : !!v;
      });
      return on?.onValue ?? null;
    }
    case "choice": {
      const v = s.getValue(field.widgets[0].id, { value: field.fieldValue }).value;
      return Array.isArray(v) ? v.map(String) : v == null ? null : String(v);
    }
  }
}

function toChecked(value: unknown): boolean {
  // Stored values are booleans once pdf.js has rendered the box; "Off" means unchecked before that.
  return typeof value === "string" ? value !== "Off" && value !== "" : !!value;
}

export async function formFieldCount(): Promise<number> {
  return (await fields()).length;
}

function describe(f: Field): FieldInfo {
  return {
    name: f.name,
    type: f.type,
    pages: [...new Set(f.widgets.map((w) => w.page))],
    value: currentValue(f),
    ...(f.type === "radio" ? { options: f.widgets.flatMap((w) => (w.onValue ? [w.onValue] : [])) } : {}),
    ...(f.type === "choice" ? { options: f.options.map((o) => o.displayValue || o.exportValue) } : {}),
    ...(f.readOnly ? { readOnly: true as const } : {}),
  };
}

export async function listFields(): Promise<{ fields: FieldInfo[]; truncated: boolean }> {
  const all = await fields();
  return { fields: all.slice(0, MAX_FIELDS).map(describe), truncated: all.length > MAX_FIELDS };
}

const YES = new Set(["yes", "true", "on", "1", "x", "✓", "checked", "check"]);
const NO = new Set(["no", "false", "off", "0", "", "unchecked", "uncheck"]);

/** Fills one field; returns what it now shows. Throws a user-readable error. */
export async function fillField(name: string, value: string): Promise<{ field: FieldInfo; page: number }> {
  const all = await fields();
  const field = all.find((f) => f.name === name) ?? all.find((f) => f.name.toLowerCase() === name.trim().toLowerCase());
  if (!field) {
    const some = all.slice(0, 12).map((f) => `"${f.name}"`).join(", ");
    throw new Error(all.length ? `there is no field called "${name}". Fields include ${some}.` : "this PDF has no form fields.");
  }
  if (field.readOnly) throw new Error(`"${field.name}" is read-only.`);
  const s = storage();
  switch (field.type) {
    case "text":
      for (const w of field.widgets) {
        s.setValue(w.id, { value });
        const el = element(w.id);
        if (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) el.value = value;
      }
      break;
    case "checkbox": {
      const key = value.trim().toLowerCase();
      const on = field.widgets.find((w) => w.onValue?.toLowerCase() === key);
      if (!on && !YES.has(key) && !NO.has(key)) throw new Error(`"${field.name}" is a checkbox: use "yes" or "no".`);
      const checked = (w: Widget) => (on ? w === on : YES.has(key));
      for (const w of field.widgets) {
        s.setValue(w.id, { value: checked(w) });
        const el = element(w.id);
        if (el instanceof HTMLInputElement) el.checked = checked(w);
      }
      break;
    }
    case "radio": {
      const target = field.widgets.find((w) => w.onValue?.toLowerCase() === value.trim().toLowerCase());
      if (!target) throw new Error(`"${field.name}" takes one of: ${field.widgets.map((w) => w.onValue).filter(Boolean).join(", ")}.`);
      for (const w of field.widgets) {
        s.setValue(w.id, { value: w === target });
        const el = element(w.id);
        if (el instanceof HTMLInputElement) el.checked = w === target;
      }
      break;
    }
    case "choice": {
      const wanted = field.multiple ? value.split(/\s*[,;\n]\s*/).filter(Boolean) : [value.trim()];
      const exports = wanted.map((v) => {
        const option = field.options.find((o) => o.exportValue.toLowerCase() === v.toLowerCase() || o.displayValue.toLowerCase() === v.toLowerCase());
        if (!option) throw new Error(`"${field.name}" takes one of: ${field.options.map((o) => o.displayValue || o.exportValue).join(", ")}.`);
        return option.exportValue;
      });
      for (const w of field.widgets) {
        s.setValue(w.id, { value: field.multiple ? exports : exports[0] });
        const el = element(w.id);
        if (el instanceof HTMLSelectElement) for (const option of el.options) option.selected = exports.includes(option.value);
      }
      break;
    }
  }
  useStore.getState().markFormsDirty();
  return { field: describe(field), page: field.widgets[0].page };
}
