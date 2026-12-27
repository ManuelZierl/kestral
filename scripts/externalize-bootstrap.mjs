import { createHash } from "node:crypto";
import { readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";

const INLINE_SCRIPT = /<script>([\s\S]*?)<\/script>/g;
const BOOTSTRAP_DIRECTORY = "_app/immutable/entry";

/**
 * Moves SvelteKit's inline start script into a file of the built client.
 *
 * SvelteKit has no option for this, and the documented HTTPS deployment serves
 * the client with `script-src 'self'`, which blocks every inline script. The
 * script stays classic and parser-blocking because it mounts the app into
 * `document.currentScript.parentElement`.
 *
 * @param {string} buildDirectory
 */
export async function externalizeBootstrap(buildDirectory) {
  const pagePath = join(buildDirectory, "index.html");
  const page = await readFile(pagePath, "utf8");
  const scripts = [...page.matchAll(INLINE_SCRIPT)];
  if (scripts.length !== 1) {
    throw new Error(`expected exactly one inline script in ${pagePath}, found ${scripts.length}`);
  }
  const [element, source] = scripts[0];
  const hash = createHash("sha256").update(source).digest("hex").slice(0, 12);
  const file = `${BOOTSTRAP_DIRECTORY}/bootstrap.${hash}.js`;
  await writeFile(join(buildDirectory, file), `${source.trim()}\n`);
  await writeFile(pagePath, page.replace(element, () => `<script src="/${file}"></script>`));
}
