// Reads configuration out of the published guides, so the qualification runs
// what the documentation says and fails when the two drift apart.
//
// Usage: node runbook.mjs <markdown file> <fence language>
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

/** The only fenced block with this language in a Markdown document. */
export function fencedBlock(markdown, language) {
  const fence = new RegExp(`^(~~~|\`\`\`)${language}\\n([\\s\\S]*?)^\\1$`, "gm");
  const blocks = [...markdown.matchAll(fence)].map((match) => match[2]);
  if (blocks.length !== 1) throw new Error(`expected exactly one '${language}' block, found ${blocks.length}`);
  return blocks[0];
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const [path, language] = process.argv.slice(2);
  if (!path || !language) throw new Error("usage: runbook.mjs <markdown file> <fence language>");
  process.stdout.write(fencedBlock((await readFile(path, "utf8")).replaceAll("\r\n", "\n"), language));
}
