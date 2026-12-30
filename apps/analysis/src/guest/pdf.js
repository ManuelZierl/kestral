// PDF documents from Markdown, tables, charts and pictures.
import { Lexer } from "marked";
import pdfMake from "pdfmake/build/pdfmake.js";

const LINE = "#c2c2c2";
const styles = {
  h1: { fontSize: 22, bold: true, margin: [0, 0, 0, 10] },
  h2: { fontSize: 16, bold: true, margin: [0, 14, 0, 6] },
  h3: { fontSize: 13, bold: true, margin: [0, 10, 0, 4] },
  text: { margin: [0, 0, 0, 8] },
  code: { fontSize: 9, margin: [8, 0, 0, 8], color: "#333333", preserveLeadingSpaces: true },
  quote: { italics: true, color: "#555555", margin: [12, 0, 0, 8] },
  cell: { fontSize: 9 },
  head: { fontSize: 9, bold: true },
};
const entities = { amp: "&", lt: "<", gt: ">", quot: '"', "#39": "'" };
const plain = text => String(text).replace(/&(amp|lt|gt|quot|#39);/g, (_, name) => entities[name]);

/** The text runs of one line of Markdown. */
const inline = (tokens = [], style = {}) => tokens.flatMap(token => {
  switch (token.type) {
    case "strong": return inline(token.tokens, { ...style, bold: true });
    case "em": return inline(token.tokens, { ...style, italics: true });
    case "del": return inline(token.tokens, { ...style, decoration: "lineThrough" });
    case "codespan": return [{ ...style, text: plain(token.text), background: "#f1f1f1" }];
    case "br": return [{ text: "\n" }];
    case "link": return inline(token.tokens, { ...style, color: "#1757ac", ...(/^https?:/i.test(token.href) ? { link: token.href } : {}) });
    case "image": return [{ ...style, text: `[${token.text || "picture"}]` }];
    default: return token.tokens ? inline(token.tokens, style) : [{ ...style, text: plain(token.text ?? token.raw) }];
  }
});

const shown = value => value === null || value === undefined ? ""
  : typeof value === "number" ? (Number.isInteger(value) ? String(value) : String(Number(value.toPrecision(12))))
  : value instanceof Date ? value.toISOString().slice(0, 10)
  : typeof value === "object" ? JSON.stringify(value) : String(value);

function grid(head, lines, numeric = []) {
  const side = index => numeric[index] ? "right" : "left";
  return {
    margin: [0, 4, 0, 12],
    table: {
      headerRows: 1,
      // A wide table shares the page; a narrow one keeps its natural size.
      widths: head.map(() => head.length > 5 ? "*" : "auto"),
      body: [
        head.map((text, index) => ({ text, style: "head", alignment: side(index) })),
        ...lines.map(line => head.map((_, index) => ({ text: line[index] ?? "", style: "cell", alignment: side(index) }))),
      ],
    },
    layout: {
      hLineWidth: line => line <= 1 ? 0.8 : 0.4, vLineWidth: () => 0, hLineColor: () => LINE,
      paddingTop: () => 4, paddingBottom: () => 4,
    },
  };
}

function rowsTable(rows) {
  if (!Array.isArray(rows) || !rows.length) throw new Error("A table in a PDF needs at least one row.");
  const lists = Array.isArray(rows[0]);
  const head = lists ? rows[0].map(shown) : [...new Set(rows.flatMap(Object.keys))];
  const body = lists ? rows.slice(1) : rows.map(row => head.map(name => row[name]));
  const numeric = head.map((_, index) => body.some(row => typeof row[index] === "number")
    && body.every(row => row[index] === null || row[index] === undefined || typeof row[index] === "number"));
  return grid(head, body.map(row => row.map(shown)), numeric);
}

const blocks = tokens => tokens.flatMap(token => {
  switch (token.type) {
    case "space": case "def": return [];
    case "heading": return [{ text: inline(token.tokens), style: `h${Math.min(3, token.depth)}`, headlineLevel: token.depth }];
    case "code": return [{ text: token.text, style: "code" }];
    case "blockquote": return [{ stack: blocks(token.tokens), style: "quote" }];
    case "hr": return [{ canvas: [{ type: "line", x1: 0, y1: 0, x2: 515, y2: 0, lineWidth: 0.6, lineColor: LINE }], margin: [0, 6, 0, 10] }];
    case "list": {
      const items = token.items.map(item => {
        const mark = item.task ? (item.checked ? "[x] " : "[ ] ") : "";
        const parts = item.tokens.filter(part => part.type !== "checkbox").flatMap(part => part.type === "text" || part.type === "paragraph"
          ? [{ text: [mark, ...inline(part.tokens ?? [part])] }] : blocks([part]));
        return parts.length === 1 ? parts[0] : { stack: parts };
      });
      return [{ [token.ordered ? "ol" : "ul"]: items, ...(token.ordered ? { start: Number(token.start) || 1 } : {}), margin: [0, 0, 0, 8] }];
    }
    case "table": {
      const numeric = token.align.map(side => side === "right");
      const runs = part => ({ text: inline(part.tokens) }).text;
      return [grid(token.header.map(runs), token.rows.map(row => row.map(runs)), numeric)];
    }
    case "paragraph": case "text": return [{ text: inline(token.tokens ?? [token]), style: "text" }];
    default: return [{ text: plain(token.raw), style: "text" }];
  }
});

const PAGE = { portrait: 515, landscape: 762 };

globalThis.__library.pdf = {
  async write(data, { chart, base64, readBytes }, options = {}) {
    const width = PAGE[options.landscape ? "landscape" : "portrait"];
    const parts = [];
    for (const part of Array.isArray(data) ? data : [data]) {
      if (typeof part === "string") {
        if (/^\s*<svg[\s>]/.test(part)) parts.push(picture(part, width));
        else parts.push(...blocks(new Lexer({ gfm: true }).lex(part)));
      } else if (part && "chart" in part) parts.push(picture(await chart(part.chart), Math.min(width, part.width ?? width)));
      else if (part && "svg" in part) parts.push(picture(await part.svg, Math.min(width, part.width ?? width)));
      else if (part && "mark" in part) parts.push(picture(await chart(part), width));
      else if (part && Array.isArray(part.table)) parts.push(rowsTable(part.table));
      else if (part && typeof part.image === "string") {
        const bytes = readBytes(part.image);
        const type = bytes[0] === 0x89 ? "png" : bytes[0] === 0xff ? "jpeg" : undefined;
        if (!type) throw new Error("A picture in a PDF must be a PNG or JPEG file.");
        parts.push({ image: `data:image/${type};base64,${base64(bytes)}`, fit: [part.width ?? width, 600], margin: [0, 4, 0, 12] });
      } else if (part && part.pageBreak === true) parts.push({ text: "", pageBreak: "after" });
      else throw new Error('A PDF needs Markdown text or a list of parts: text, {chart: spec}, {table: rows}, {image: "photo.png"} or {pageBreak: true}.');
    }
    const bytes = await pdfMake.createPdf({
      pageSize: "A4", pageOrientation: options.landscape ? "landscape" : "portrait", pageMargins: [40, 48, 40, 52],
      info: { title: options.title ?? "Document" },
      content: parts, styles, defaultStyle: { font: "Roboto", fontSize: 10.5, lineHeight: 1.25, color: "#191919" },
      footer: (page, pages) => ({ text: `${page} / ${pages}`, alignment: "center", fontSize: 8, color: "#666666", margin: [0, 18, 0, 0] }),
      // A heading does not stay behind at the end of a page.
      pageBreakBefore: (node, { getFollowingNodesOnPage }) => node.headlineLevel > 0 && getFollowingNodesOnPage().length === 0,
    }).getBuffer();
    return new Uint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  },
};

const picture = (svg, width) => {
  const own = Number(/<svg[^>]*\swidth="([\d.]+)"/.exec(svg)?.[1]);
  return { svg, width: own ? Math.min(own * 0.85, width) : width, margin: [0, 4, 0, 12] };
};

const fonts = {};
for (const name of ["Regular", "Medium", "Italic", "MediumItalic"]) {
  // Handed over as bytes: decoding them from text would take longer than the document.
  fonts[`Roboto-${name}.ttf`] = { data: new Uint8Array(globalThis.__font(`Roboto-${name}.ttf`)) };
}
pdfMake.addVirtualFileSystem(fonts);
pdfMake.addFonts({ Roboto: { normal: "Roboto-Regular.ttf", bold: "Roboto-Medium.ttf", italics: "Roboto-Italic.ttf", bolditalics: "Roboto-MediumItalic.ttf" } });
