import assert from "node:assert/strict";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { externalizeBootstrap } from "./externalize-bootstrap.mjs";

async function build(t, body) {
  const directory = await mkdtemp(join(tmpdir(), "kestral-bootstrap-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  await mkdir(join(directory, "_app/immutable/entry"), { recursive: true });
  await writeFile(join(directory, "index.html"), `<!doctype html><body>${body}</body>\n`);
  return directory;
}

test("leaves no inline script for a script-src 'self' policy to block", async (t) => {
  const directory = await build(t, "<div>\n<script>\n  start('$&');\n</script>\n</div>");

  await externalizeBootstrap(directory);

  const page = await readFile(join(directory, "index.html"), "utf8");
  assert.doesNotMatch(page, /<script>/);
  const [, file] = page.match(/<div>\n<script src="\/(_app\/immutable\/entry\/bootstrap\.[0-9a-f]{12}\.js)"><\/script>\n<\/div>/);
  assert.equal(await readFile(join(directory, file), "utf8"), "start('$&');\n");
});

test("fails the build when the generated page no longer has exactly one start script", async (t) => {
  await assert.rejects(externalizeBootstrap(await build(t, "<div></div>")), /found 0/);
  await assert.rejects(externalizeBootstrap(await build(t, "<script>a()</script><script>b()</script>")), /found 2/);
});
