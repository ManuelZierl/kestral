// Reads configuration out of the published guides, so the qualification runs
// what the documentation says and fails when the two drift apart.
//
// Usage: node runbook.mjs <lan-access.md> proxy|service [release]
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

function only(what, matches) {
  if (matches.length !== 1) throw new Error(`expected exactly one ${what}, found ${matches.length}`);
  return matches[0];
}

/** The only fenced block with this language in a Markdown document. */
export function fencedBlock(markdown, language) {
  const fence = new RegExp(`^ *(~~~|\`\`\`)${language}\\n([\\s\\S]*?)^ *\\1$`, "gm");
  return only(`'${language}' block`, [...markdown.matchAll(fence)].map((match) => match[2]));
}

/** The guide's Caddyfile, with the exceptions it lists for v0.1.0-alpha.1. */
export function proxyConfiguration(markdown, release) {
  let config = fencedBlock(markdown, "caddyfile");
  if (release !== "v0.1.0-alpha.1") return config;
  const replace = (from, to) => {
    only(`"${from}" in the Caddyfile`, config.match(new RegExp(from.replaceAll(".", "\\."), "g")) ?? []);
    config = config.replace(from, () => to);
  };
  replace("script-src 'self'", only("script-src exception", markdown.match(/script-src 'self' 'sha256-[A-Za-z0-9+/]+='/g) ?? []));
  replace("auto_https disable_redirects", `auto_https disable_redirects\n${fencedBlock(markdown, "caddy-global").trim()}`);
  replace("reverse_proxy 127.0.0.1:4310", fencedBlock(markdown, "caddy").trim());
  return config;
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const [path, part, release] = process.argv.slice(2);
  const markdown = (await readFile(path, "utf8")).replaceAll("\r\n", "\n");
  if (part === "proxy") process.stdout.write(proxyConfiguration(markdown, release));
  else if (part === "service") process.stdout.write(fencedBlock(markdown, "ini"));
  else throw new Error("usage: runbook.mjs <lan-access.md> proxy|service [release]");
}
