// Spreadsheets and ZIP files.
import { read, utils, write } from "@e965/xlsx";
import { zipSync } from "fflate";

const day = value => {
  const text = value.toISOString();
  return text.endsWith("T00:00:00.000Z") ? text.slice(0, 10) : text.slice(0, 19).replace("T", " ");
};

globalThis.__library.sheet = {
  read(bytes) {
    const book = read(bytes, { type: "array", cellDates: true, UTC: true });
    return {
      names: book.SheetNames,
      rows(name = book.SheetNames[0]) {
        const sheet = book.Sheets[name];
        if (!sheet) throw new Error(`There is no sheet ${JSON.stringify(name)}. Sheets: ${book.SheetNames.join(", ")}`);
        return utils.sheet_to_json(sheet, { defval: null, UTC: true }).map(row => Object.fromEntries(
          Object.entries(row).map(([key, value]) => [key, value instanceof Date ? day(value) : value])));
      },
    };
  },

  /** Rows, or sheets by name. Text stays text, also when it starts with "=". */
  write(data) {
    if (typeof data === "string") throw new Error("A spreadsheet needs rows, for example [{month: \"May\", sales: 12}], or sheets by name.");
    const sheets = Array.isArray(data) ? { Sheet1: data } : data;
    const book = utils.book_new();
    for (const [name, rows] of Object.entries(sheets)) {
      if (!Array.isArray(rows)) throw new Error(`The sheet ${JSON.stringify(name)} needs a list of rows.`);
      const header = rows.length && !Array.isArray(rows[0]) ? [...new Set(rows.flatMap(row => Object.keys(row ?? {})))] : undefined;
      const lines = header ? [header, ...rows.map(row => header.map(key => row?.[key]))] : rows;
      const sheet = {};
      let width = 0;
      const widths = [];
      lines.forEach((line, r) => {
        if (!Array.isArray(line)) throw new Error(`The rows of the sheet ${JSON.stringify(name)} must all be objects or all be lists.`);
        width = Math.max(width, line.length);
        line.forEach((value, c) => {
          if (value === null || value === undefined || value === "") return;
          sheet[utils.encode_cell({ r, c })] = cell(value);
          const shown = value?.formula ? 10 : value instanceof Date ? 11 : String(value).length;
          widths[c] = Math.min(60, Math.max(widths[c] ?? 8, shown + 2));
        });
      });
      sheet["!ref"] = utils.encode_range({ s: { r: 0, c: 0 }, e: { r: Math.max(0, lines.length - 1), c: Math.max(0, width - 1) } });
      sheet["!cols"] = Array.from({ length: width }, (_, index) => ({ wch: widths[index] ?? 8 }));
      if (header && rows.length) sheet["!autofilter"] = { ref: sheet["!ref"] };
      utils.book_append_sheet(book, sheet, name.replace(/[\\/?*[\]:]/g, " ").slice(0, 31) || "Sheet", true);
    }
    if (!book.SheetNames.length) throw new Error("A spreadsheet needs at least one sheet.");
    return new Uint8Array(write(book, { type: "array", bookType: "xlsx", compression: true }));
  },

  zip: parts => zipSync(parts, { mtime: new Date(1980, 0, 1) }),
};

function cell(value) {
  if (typeof value === "number") return Number.isFinite(value) ? { t: "n", v: value } : { t: "s", v: String(value) };
  if (typeof value === "boolean") return { t: "b", v: value };
  if (value instanceof Date) return { t: "n", v: value.getTime() / 86400000 + 25569, z: "yyyy-mm-dd" };
  if (typeof value === "object" && typeof value.formula === "string") {
    const known = typeof value.value === "number" ? { t: "n", v: value.value } : typeof value.value === "string" ? { t: "s", v: value.value } : { t: "n", v: 0 };
    return { ...known, f: value.formula.replace(/^=/, "") };
  }
  const text = typeof value === "string" ? value : JSON.stringify(value) ?? String(value);
  if (text.length > 32767) throw new Error("A spreadsheet cell holds at most 32,767 characters.");
  return { t: "s", v: text };
}
