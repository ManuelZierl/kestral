import assert from "node:assert/strict";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import test from "node:test";
import { clearAmbientEnvironment, refuseRedirects, supportsRuntime } from "../src/runtime.ts";

test("enforces the pi-ai Node runtime floor", () => {
  assert.equal(supportsRuntime("22.18.0"), false);
  assert.equal(supportsRuntime("22.19.0"), true);
  assert.equal(supportsRuntime("23.0.0"), true);
  assert.equal(supportsRuntime("invalid"), false);
});

test("clears ambient auth while preserving Windows runtime variables", () => {
  const windowsEnvironment = {
    SystemRoot: "C:\\Windows",
    WINDIR: "C:\\Windows",
    OPENAI_API_KEY: "secret",
    HTTPS_PROXY: "http://proxy.example",
  };
  clearAmbientEnvironment(windowsEnvironment, "win32");
  assert.deepEqual(windowsEnvironment, {
    SystemRoot: "C:\\Windows",
    WINDIR: "C:\\Windows",
  });

  const unixEnvironment = { SystemRoot: "/not-used", OPENAI_API_KEY: "secret" };
  clearAmbientEnvironment(unixEnvironment, "linux");
  assert.deepEqual(unixEnvironment, {});
});

async function listen(server: Server): Promise<string> {
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  return `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
}

test("refuses every redirect, whatever the caller asks for", async (t) => {
  let elsewhereHits = 0;
  const elsewhere = createServer((_request, response) => {
    elsewhereHits += 1;
    response.end("leaked");
  });
  const elsewhereUrl = await listen(elsewhere);
  const provider = createServer((request, response) => {
    if (request.url === "/ok") return response.end("ok");
    response.writeHead(307, { location: `${elsewhereUrl}${request.url}` }).end();
  });
  const providerUrl = await listen(provider);
  t.after(() => {
    provider.close();
    elsewhere.close();
  });

  const target = { fetch: globalThis.fetch };
  refuseRedirects(target);

  assert.equal(await (await target.fetch(`${providerUrl}/ok`)).text(), "ok");
  await assert.rejects(target.fetch(`${providerUrl}/v1/chat`, { method: "POST", body: "prompt", redirect: "follow" }));
  await assert.rejects(target.fetch(new Request(`${providerUrl}/v1/models`, { redirect: "follow" })));
  assert.equal(elsewhereHits, 0);
});
