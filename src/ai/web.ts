// Online research for the assistant: searching the web and reading a page (or
// a PDF) as text. The Rust side fetches; the parsing here uses inert documents,
// so nothing in a page runs or loads.
import { backend } from "../backend";
import { openPdf } from "../pdf/pdfjs";
import { textOf } from "./documentText";

export interface SearchHit {
  title: string;
  url: string;
  snippet: string;
}

export interface WebPage {
  url: string;
  title: string;
  text: string;
  links: { text: string; url: string }[];
}

const MAX_HITS = 10;
const MAX_LINKS = 60;

const squeeze = (text: string | null | undefined) => (text ?? "").replace(/\s+/g, " ").trim();

/** Searches with DuckDuckGo's plain page, which needs no account or key. */
export async function searchWeb(query: string): Promise<SearchHit[]> {
  const { bytes } = await backend.webFetch(`https://html.duckduckgo.com/html/?q=${encodeURIComponent(query)}`);
  const page = new DOMParser().parseFromString(new TextDecoder().decode(bytes), "text/html");
  const hits: SearchHit[] = [];
  for (const result of page.querySelectorAll(".result:not(.result--ad)")) {
    const link = result.querySelector<HTMLAnchorElement>("a.result__a");
    const href = link?.getAttribute("href");
    if (!link || !href) continue;
    // Results link through a redirect that carries the real address.
    const target = new URL(href, "https://duckduckgo.com");
    const url = target.searchParams.get("uddg") ?? target.href;
    if (!/^https?:/.test(url) || hits.some((h) => h.url === url)) continue;
    hits.push({ title: squeeze(link.textContent), url, snippet: squeeze(result.querySelector(".result__snippet")?.textContent) });
    if (hits.length >= MAX_HITS) break;
  }
  if (!hits.length && !page.querySelector(".no-results")) {
    throw new Error("the search service isn't answering right now (it limits how often it can be used). Wait a little, or read a page you know the address of.");
  }
  return hits;
}

/** A page's text: HTML, plain text or a PDF. */
export async function readWebPage(address: string): Promise<WebPage> {
  const { url, contentType, bytes } = await backend.webFetch(/^[a-z]+:\/\//i.test(address.trim()) ? address : `https://${address.trim()}`);
  const type = contentType.split(";")[0].trim().toLowerCase();
  const isPdf = bytes[0] === 0x25 && bytes[1] === 0x50 && bytes[2] === 0x44 && bytes[3] === 0x46; // %PDF
  if (isPdf) return readPdf(url, bytes);
  if (type && !/^text\/|html|json|xml|javascript/.test(type)) throw new Error(`that address is a file this assistant can't read (${type}).`);
  const source = decode(bytes, contentType);
  if (type && !/html|xml/.test(type)) return { url, title: "", text: source.trim(), links: [] };
  return readHtml(url, source);
}

async function readPdf(url: string, bytes: Uint8Array): Promise<WebPage> {
  const doc = await openPdf(bytes).promise;
  try {
    const pages = await textOf(doc);
    return { url, title: decodeURIComponent(url.split(/[?#]/)[0].split("/").pop() ?? ""), text: pages.map((p) => `--- Page ${p.page} ---\n${p.text}`).join("\n\n"), links: [] };
  } finally {
    void doc.loadingTask.destroy();
  }
}

/** Decodes by the encoding the server or the page names (older Japanese pages aren't UTF-8). */
function decode(bytes: Uint8Array, contentType: string): string {
  const named = /charset=["']?([\w-]+)/i;
  const start = new TextDecoder("latin1").decode(bytes.subarray(0, 4096));
  const label = named.exec(contentType)?.[1] ?? named.exec(start)?.[1] ?? "utf-8";
  try {
    return new TextDecoder(label).decode(bytes);
  } catch {
    return new TextDecoder().decode(bytes);
  }
}

const CLUTTER = "script, style, noscript, template, svg, iframe, object, nav, footer, dialog, [hidden], [aria-hidden='true'], [role='navigation'], [role='banner'], [role='dialog']";
const BLOCKS = new Set("ADDRESS ARTICLE ASIDE BLOCKQUOTE DD DETAILS DIV DL DT FIGCAPTION FIGURE FORM H1 H2 H3 H4 H5 H6 HEADER HR LI MAIN OL P PRE SECTION SUMMARY TABLE TBODY THEAD TR UL".split(" "));

function readHtml(url: string, source: string): WebPage {
  const page = new DOMParser().parseFromString(source, "text/html");
  const title = squeeze(page.querySelector("title")?.textContent);
  for (const el of page.querySelectorAll(CLUTTER)) el.remove();
  const whole = page.body;
  // The main part when the page marks one that holds most of what it says.
  const main = [...page.querySelectorAll("main, article, [role='main']")].sort((a, b) => (b.textContent?.length ?? 0) - (a.textContent?.length ?? 0))[0];
  const root = main && squeeze(main.textContent).length > squeeze(whole.textContent).length * 0.4 ? main : whole;
  const text = textIn(root)
    .replace(/[^\S\n]+/g, " ")
    .replace(/ *\n */g, "\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
  const links: WebPage["links"] = [];
  for (const a of root.querySelectorAll("a[href]")) {
    const label = squeeze(a.textContent);
    let target: URL;
    try {
      target = new URL(a.getAttribute("href") ?? "", url);
    } catch {
      continue;
    }
    target.hash = "";
    if (!label || !/^https?:$/.test(target.protocol) || target.href === url || links.some((l) => l.url === target.href)) continue;
    links.push({ text: label.slice(0, 120), url: target.href });
    if (links.length >= MAX_LINKS) break;
  }
  if (!text) throw new Error("the page has no readable text (it may need a browser or a sign-in).");
  return { url, title, text, links };
}

function textIn(node: Node): string {
  if (node.nodeType === Node.TEXT_NODE) return (node.textContent ?? "").replace(/\s+/g, " ");
  if (!(node instanceof Element)) return "";
  if (node.tagName === "BR") return "\n";
  if (node.tagName === "PRE") return `\n${node.textContent ?? ""}\n`;
  const inner = [...node.childNodes].map(textIn).join("");
  if (/^H[1-6]$/.test(node.tagName)) return `\n\n## ${squeeze(inner)}\n`;
  if (node.tagName === "LI") return `\n- ${inner.trim()}`;
  if (node.tagName === "TD" || node.tagName === "TH") return `${squeeze(inner)} | `;
  if (node.tagName === "P") return `\n\n${inner}\n`;
  return BLOCKS.has(node.tagName) ? `\n${inner}\n` : inner;
}
