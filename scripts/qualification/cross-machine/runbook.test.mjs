import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

import { fencedBlock, proxyConfiguration } from "./runbook.mjs";

const guide = (await readFile(new URL("../../../docs/lan-access.md", import.meta.url), "utf8")).replaceAll("\r\n", "\n");

test("the LAN guide contains one proxy and one service configuration", () => {
  assert.match(fencedBlock(guide, "ini"), /^ExecStart=\/opt\/kestral\/host-server$/m);
  const current = proxyConfiguration(guide, "");
  assert.match(current, /script-src 'self';/);
  assert.doesNotMatch(current, /keepalive/);
});

test("the v0.1.0-alpha.1 exceptions apply to the documented proxy", () => {
  const published = proxyConfiguration(guide, "v0.1.0-alpha.1");
  assert.match(published, /script-src 'self' 'sha256-[^']+=';/);
  assert.match(published, /^\{[^}]*auto_https disable_redirects\s+servers \{\s+protocols h1\s+\}\s+\}/);
  assert.match(published, /reverse_proxy 127\.0\.0\.1:4310 \{\s+transport http \{\s+keepalive off\s+\}\s+\}/);
});

test("an ambiguous guide is refused", () => {
  assert.throws(() => fencedBlock(`${guide}\n~~~ini\nx\n~~~\n`, "ini"), /exactly one 'ini' block, found 2/);
});
