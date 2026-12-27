import assert from "node:assert/strict";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import test from "node:test";
import {
  clearAmbientEnvironment,
  observeProvider,
  providerFailureCode,
  refuseRedirects,
  supportsRuntime,
  type ProviderObservation,
} from "../src/runtime.ts";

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

test("names the cause of a failed provider request", async (t) => {
  const provider = createServer((request, response) => {
    const status = Number(request.url?.slice(1));
    if (status === 307) return response.writeHead(307, { location: "http://127.0.0.1:1/" }).end();
    if (request.url === "/page") return response.writeHead(200, { "content-type": "text/html" }).end("<html>");
    if (request.url === "/garbage") return response.writeHead(200, { "content-type": "text/event-stream" }).end("data: {");
    if (request.url === "/drop") {
      response.writeHead(200, { "content-type": "text/event-stream" });
      response.write("data: {}\n\n", () => response.socket?.destroy());
      return;
    }
    response.writeHead(status).end();
  });
  const url = await listen(provider);
  t.after(() => provider.close());
  const target = { fetch: globalThis.fetch };
  refuseRedirects(target);

  const cause = async (path: string): Promise<string> => {
    const seen: ProviderObservation = {};
    await observeProvider(seen, async () => {
      try {
        await (await target.fetch(path.startsWith("http") ? path : `${url}${path}`)).text();
      } catch { /* the cause is what is under test */ }
    });
    return providerFailureCode(seen);
  };

  assert.equal(await cause("/401"), "provider_auth");
  assert.equal(await cause("/429"), "provider_rate_limit");
  assert.equal(await cause("/500"), "provider_server");
  assert.equal(await cause("/404"), "provider_rejected");
  assert.equal(await cause("/307"), "provider_redirect");
  assert.equal(await cause("http://127.0.0.1:1/"), "provider_unreachable");
  assert.equal(await cause("/drop"), "provider_disconnected");
  assert.equal(await cause("/garbage"), "provider_invalid_response");
  assert.equal(await cause("/page"), "provider_not_api");
  assert.equal(providerFailureCode({}), "provider_error");
});
