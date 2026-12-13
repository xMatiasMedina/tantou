// Copies the pdf.js runtime data (CJK CMaps, standard fonts, wasm decoders, ICC profiles)
// into public/pdfjs so both the dev server and the bundled app serve them locally.
import { cpSync, existsSync, mkdirSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const source = join(root, "node_modules", "pdfjs-dist");
const target = join(root, "public", "pdfjs");

rmSync(target, { recursive: true, force: true });
mkdirSync(target, { recursive: true });
for (const dir of ["cmaps", "standard_fonts", "wasm", "iccs"]) {
  const from = join(source, dir);
  if (existsSync(from)) cpSync(from, join(target, dir), { recursive: true });
}
console.log("pdf.js assets copied to public/pdfjs");
