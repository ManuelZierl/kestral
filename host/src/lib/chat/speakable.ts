import { formulaSource } from "./formula";
import { renderMarkdown } from "./markdown";

/** Short, so that the voice starts soon. */
const FIRST_PART = 160;
/** About half a minute of speech, and well below the host's limit. */
const PART = 400;
const SAMPLE = 1500;

export interface Speakable {
  parts: string[];
  /** A longer piece, so that a provider can tell the language. */
  sample: string;
  /** What was left out, because nobody wants to hear it. */
  without: "Code" | "Formulas" | "Code and formulas" | null;
}

/** What a reply sounds like: its words, without the marks that format them. */
export function speakable(markdown: string): Speakable {
  const page = new DOMParser().parseFromString(renderMarkdown(markdown.replace(/ ?\[src:[0-9a-f]{16}\]/g, "")), "text/html").body;
  const code = page.querySelectorAll("pre");
  for (const block of code) block.remove();
  const formulas = page.querySelectorAll("chat-formula[data-display]");
  for (const formula of formulas) formula.remove();
  // A short one belongs to its sentence.
  for (const formula of page.querySelectorAll("chat-formula")) {
    formula.replaceWith(formulaSource(formula.textContent ?? "").replace(/\\([a-zA-Z]+)|[{}\\]/g, " $1 "));
  }
  for (const row of page.querySelectorAll("tr")) {
    const cells = [...row.children].map((cell) => cell.textContent?.trim()).filter(Boolean);
    row.replaceChildren(cells.join(", "));
  }
  for (const link of page.querySelectorAll("a")) {
    // An address says nothing when spelled out, but its site does.
    const address = /^https?:\/\/([^/\s]+)/.exec(link.textContent ?? "");
    if (address) link.replaceChildren(address[1]);
  }
  for (const end of page.querySelectorAll("p, h1, h2, h3, h4, h5, h6, li, tr, blockquote, div, br, hr")) end.after("\n");
  // A list item ends where a list inside it begins.
  for (const list of page.querySelectorAll("li ul, li ol")) list.before("\n");

  const sentences = (page.textContent ?? "")
    .replace(/\bhttps?:\/\/([^/\s]+)\S*/g, "$1")
    .replace(/[\p{Extended_Pictographic}\u{fe0f}\u{200d}]/gu, "")
    .split("\n")
    .map((line) => line.replace(/\s+/g, " ").trim())
    .filter((line) => /[\p{L}\p{N}]/u.test(line))
    .flatMap((line) => sentencesOf(/[.!?:;…]["'»“”)\]]*$/.test(line) ? line : `${line}.`));

  const parts: string[] = [];
  for (const sentence of sentences.flatMap(shortened)) {
    const last = parts.at(-1);
    if (last && last.length + 1 + sentence.length <= (parts.length === 1 ? FIRST_PART : PART)) {
      parts[parts.length - 1] = `${last} ${sentence}`;
    } else {
      parts.push(sentence);
    }
  }
  return { parts, sample: sentences.join(" ").slice(0, SAMPLE), without: code.length ? (formulas.length ? "Code and formulas" : "Code") : formulas.length ? "Formulas" : null };
}

const segmenter = typeof Intl.Segmenter === "function" ? new Intl.Segmenter(undefined, { granularity: "sentence" }) : null;

function sentencesOf(line: string): string[] {
  const found = segmenter ? Array.from(segmenter.segment(line), ({ segment }) => segment) : line.split(/(?<=[.!?…])\s+/);
  return found.map((sentence) => sentence.trim()).filter(Boolean);
}

/** Cut a sentence that is too long for one part, at a comma if there is one. */
function shortened(sentence: string): string[] {
  const pieces: string[] = [];
  let rest = sentence;
  while (rest.length > PART) {
    const start = rest.slice(0, PART);
    const comma = Math.max(start.lastIndexOf(", "), start.lastIndexOf("; "), start.lastIndexOf(": "));
    const end = comma > PART / 3 ? comma + 1 : start.lastIndexOf(" ") > 0 ? start.lastIndexOf(" ") : PART;
    pieces.push(rest.slice(0, end).trim());
    rest = rest.slice(end).trim();
  }
  return [...pieces, rest];
}
