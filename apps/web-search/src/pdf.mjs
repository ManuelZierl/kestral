// Runs in a worker thread for one PDF, see `pdfPages` in dist/backend/server.mjs.
import { parentPort, workerData } from "node:worker_threads";
import { getDocumentProxy } from "unpdf";

const MAX_PAGES = 200;
const MAX_CHARACTERS = 1_000_000;

const pdf = await getDocumentProxy(new Uint8Array(workerData), { isEvalSupported: false, verbosity: 0 });
const pages = [];
let characters = 0;
for (let number = 1; number <= Math.min(pdf.numPages, MAX_PAGES) && characters < MAX_CHARACTERS; number += 1) {
  const page = await pdf.getPage(number);
  const { items } = await page.getTextContent();
  let text = "";
  // A word divided at the end of a line is one word again, but not "pre- and".
  for (const { str = "", hasEOL } of items) text += str + (hasEOL ? "\n" : "");
  text = text.replace(/(\p{Ll})[-\u00ad]\n(?!(?:and|or|und|oder)\b)(\p{Ll})/gu, "$1$2");
  characters += text.length;
  pages.push(text);
  page.cleanup();
}
const title = await pdf.getMetadata().then(({ info }) => info?.Title, () => undefined);
parentPort.postMessage({ pages, total: pdf.numPages, title: typeof title === "string" ? title : undefined });
