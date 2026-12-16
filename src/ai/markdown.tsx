// A small Markdown subset for assistant answers, built as React elements (no
// HTML strings, so nothing the model writes can run): paragraphs, headings,
// bullet and numbered lists, tables, bold, italic, inline code, code blocks,
// web links (opened in the browser), and page mentions ("page 3", "página 3",
// "3ページ") turned into links.
import { Fragment, type ReactNode } from "react";
import { openExternal } from "../host";

type Block =
  | { kind: "p" | "h"; text: string }
  | { kind: "ul" | "ol"; items: string[] }
  | { kind: "code"; text: string }
  | { kind: "table"; head: string[]; rows: string[][]; align: Align[] };

type Align = "left" | "right" | "center";

const TABLE_RULE = /^\s*\|?\s*:?-{2,}:?\s*(\|\s*:?-{2,}:?\s*)*\|?\s*$/;

function cells(line: string): string[] {
  return line
    .trim()
    .replace(/^\|/, "")
    .replace(/\|$/, "")
    .split("|")
    .map((cell) => cell.trim());
}

function blocks(source: string): Block[] {
  const out: Block[] = [];
  const lines = source.replace(/\r\n?/g, "\n").split("\n");
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (line.startsWith("```")) {
      const body: string[] = [];
      for (i++; i < lines.length && !lines[i].startsWith("```"); i++) body.push(lines[i]);
      out.push({ kind: "code", text: body.join("\n") });
      continue;
    }
    if (!line.trim()) continue;
    // A table: a header row, a |---|---| rule, then rows until a line without a pipe.
    if (line.includes("|") && TABLE_RULE.test(lines[i + 1] ?? "") && lines[i + 1].includes("-")) {
      const head = cells(line);
      const align = cells(lines[i + 1]).map((rule): Align => (rule.endsWith(":") ? (rule.startsWith(":") ? "center" : "right") : "left"));
      const rows: string[][] = [];
      for (i += 2; i < lines.length && lines[i].includes("|"); i++) rows.push(cells(lines[i]));
      i--;
      out.push({ kind: "table", head, rows, align });
      continue;
    }
    const heading = /^#{1,6}\s+(.*)$/.exec(line);
    if (heading) {
      out.push({ kind: "h", text: heading[1] });
      continue;
    }
    const bullet = /^\s*[-*•]\s+(.*)$/.exec(line);
    const numbered = /^\s*\d+[.)]\s+(.*)$/.exec(line);
    if (bullet || numbered) {
      const kind = bullet ? "ul" : "ol";
      const last = out.at(-1);
      const text = (bullet ?? numbered)![1];
      if (last && last.kind === kind) last.items.push(text);
      else out.push({ kind, items: [text] });
      continue;
    }
    const last = out.at(-1);
    if (last && last.kind === "p" && lines[i - 1]?.trim()) last.text += `\n${line}`;
    else out.push({ kind: "p", text: line });
  }
  return out;
}

const PAGE_MENTION = String.raw`\b(?:pages?|p\.|p[áa]ginas?|p[áa]g\.)\s*\d+(?:\s*[–-]\s*\d+)?|\d+(?:\s*[〜~–-]\s*\d+)?\s*ページ`;
const MARKDOWN_LINK = String.raw`\[[^\]\n]+\]\(https?:\/\/(?:[^\s()]|\([^\s()]*\))+\)`;
const BARE_LINK = String.raw`https?:\/\/[^\s<>"'|*]+[^\s<>"'|*.,;:!?)\]]`;
const INLINE = new RegExp(String.raw`(${MARKDOWN_LINK}|${BARE_LINK}|\*\*[^*]+\*\*|(?<!\w)__[^_]+__(?!\w)|\*[^*\s][^*]*\*|(?<!\w)_[^_\s][^_]*_(?!\w)|` + "`[^`]+`|" + PAGE_MENTION + ")", "gi");

/** Goes to a page; `before` is the text leading up to the mention, which may name the PDF. */
export type GoTo = (page: number, before: string) => void;

function inline(text: string, goTo: GoTo): ReactNode[] {
  const parts = text.split(INLINE);
  return parts.map((part, i) => {
    if (i % 2 === 0) return <Fragment key={i}>{part}</Fragment>;
    const link = /^\[([^\]]+)\]\((.+)\)$/.exec(part) ?? (/^https?:/.test(part) ? [part, part, part] : null);
    if (link) {
      return (
        <a
          key={i}
          className="page-link"
          href={link[2]}
          title={link[2]}
          onClick={(e) => {
            e.preventDefault();
            void openExternal(link[2]);
          }}
        >
          {link[1]}
        </a>
      );
    }
    if (/^(\*\*|__)/.test(part)) return <strong key={i}>{inline(part.slice(2, -2), goTo)}</strong>;
    if (part.startsWith("`")) return <code key={i}>{part.slice(1, -1)}</code>;
    if (/^[*_]/.test(part)) return <em key={i}>{inline(part.slice(1, -1), goTo)}</em>;
    const page = Number(/\d+/.exec(part)?.[0]);
    return (
      <button key={i} type="button" className="page-link" onClick={() => goTo(page, parts.slice(0, i).join(""))}>
        {part}
      </button>
    );
  });
}

function lines(text: string, goTo: GoTo): ReactNode[] {
  return text.split("\n").flatMap((line, i) => (i ? [<br key={`br${i}`} />, ...inline(line, goTo)] : inline(line, goTo)));
}

export function Markdown({ text, goTo }: { text: string; goTo: GoTo }) {
  return (
    <>
      {blocks(text).map((block, i) => {
        switch (block.kind) {
          case "h":
            return (
              <p key={i} className="md-heading">
                {inline(block.text, goTo)}
              </p>
            );
          case "ul":
          case "ol": {
            const List = block.kind;
            return (
              <List key={i}>
                {block.items.map((item, j) => (
                  <li key={j}>{inline(item, goTo)}</li>
                ))}
              </List>
            );
          }
          case "code":
            return <pre key={i}>{block.text}</pre>;
          case "table":
            return (
              <div key={i} className="md-table">
                <table>
                  <thead>
                    <tr>
                      {block.head.map((cell, j) => (
                        <th key={j} style={{ textAlign: block.align[j] ?? "left" }}>
                          {inline(cell, goTo)}
                        </th>
                      ))}
                    </tr>
                  </thead>
                  <tbody>
                    {block.rows.map((row, r) => (
                      <tr key={r}>
                        {block.head.map((_, j) => (
                          <td key={j} style={{ textAlign: block.align[j] ?? "left" }}>
                            {inline(row[j] ?? "", goTo)}
                          </td>
                        ))}
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            );
          default:
            return <p key={i}>{lines(block.text, goTo)}</p>;
        }
      })}
    </>
  );
}
