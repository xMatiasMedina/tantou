// pdf.js configuration shared by the viewer, thumbnails and printing.
import { GlobalWorkerOptions, getDocument, type PDFDocumentLoadingTask } from "pdfjs-dist";
import workerUrl from "pdfjs-dist/build/pdf.worker.min.mjs?url";

GlobalWorkerOptions.workerSrc = workerUrl;

const asset = (dir: string) => new URL(`/pdfjs/${dir}/`, window.location.href).href;

/** Opens PDF bytes. CMaps and standard fonts are served locally (needed for CJK and non-embedded fonts). */
export function openPdf(data: Uint8Array, password?: string): PDFDocumentLoadingTask {
  return getDocument({
    data,
    password,
    cMapUrl: asset("cmaps"),
    standardFontDataUrl: asset("standard_fonts"),
    wasmUrl: asset("wasm"),
    iccUrl: asset("iccs"),
    enableHWA: true,
    enableXfa: false,
  });
}

/** CSS pixels per PDF point at 100% zoom (pdf.js renders 1pt as 96/72 px). */
export const CSS_UNITS = 96 / 72;
