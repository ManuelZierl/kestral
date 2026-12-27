import assert from "node:assert/strict";
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { test } from "node:test";
import { once } from "node:events";
import { refuseRedirects } from "../src/runtime.ts";
import type { HostMessage } from "../src/protocol.ts";
import { providerPayload, WorkerService } from "../src/service.ts";

async function withServer(
  handle: (request: IncomingMessage, response: ServerResponse) => void,
  run: (baseUrl: string) => Promise<void>,
): Promise<void> {
  const server = createServer(handle);
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const address = server.address();
  assert(address && typeof address === "object");
  try {
    await run(`http://127.0.0.1:${address.port}/v1`);
  } finally {
    server.close();
    await once(server, "close");
  }
}

test("streams a pi-ai OpenAI-compatible completion and normalizes usage", async () => {
  await withServer((request, response) => {
    assert.equal(request.url, "/v1/chat/completions");
    assert.equal(request.headers.authorization, "Bearer integration-secret");
    let body = "";
    request.setEncoding("utf8");
    request.on("data", (chunk: string) => body += chunk);
    request.on("end", () => {
      const payload = JSON.parse(body) as Record<string, unknown>;
      assert.equal(payload.stream, true);
      assert.equal(payload.stream_options, undefined);
      response.writeHead(200, { "content-type": "text/event-stream" });
      response.write('data: {"choices":[{"index":0,"delta":{"role":"assistant","content":"Hello"},"finish_reason":null}]}\n\n');
      response.write('data: {"choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":1,"total_tokens":4,"prompt_tokens_details":{"cached_tokens":2}}}\n\n');
      response.end("data: [DONE]\n\n");
    });
  }, async (baseUrl) => {
    const events: Record<string, unknown>[] = [];
    await new WorkerService().handle({
      command: "generate",
      request_id: "generate-1",
      provider: { kind: "open-ai-compatible", base_url: baseUrl, api_key: "integration-secret" },
      model: "fixture-model",
      messages: [{ role: "user", content: "hello" }],
      timeout_ms: 5_000,
    }, (event) => events.push(event));

    assert(events.some((event) => event.type === "stream-delta" && event.content === "Hello"));
    const completed = events.find((event) => event.type === "completed");
    assert(completed);
    const response = completed.response as Record<string, unknown>;
    assert.deepEqual(response.message, { role: "assistant", content: "Hello" });
    assert.deepEqual(response.usage, {
      prompt_tokens: 3,
      completion_tokens: 1,
      total_tokens: 4,
      cache_read_tokens: 2,
      cache_write_tokens: 0,
      cost: 0,
    });
    const metrics = response.provider_metrics as Record<string, unknown>;
    assert.equal(typeof metrics.time_to_first_token_ms, "number");
    assert.equal(typeof metrics.total_latency_ms, "number");
    assert.ok(Number.isInteger(metrics.time_to_first_token_ms));
    assert.ok(Number.isInteger(metrics.total_latency_ms));
    assert.ok((metrics.total_latency_ms as number) >= (metrics.time_to_first_token_ms as number));
  });
});

test("generates through a local server that needs no API key", async () => {
  for (const kind of ["ollama", "open-ai-compatible"] as const) {
    await withServer((request, response) => {
      request.resume();
      response.writeHead(200, { "content-type": "text/event-stream" });
      response.write('data: {"choices":[{"index":0,"delta":{"role":"assistant","content":"Hello"},"finish_reason":null}]}\n\n');
      response.write('data: {"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}\n\n');
      response.end("data: [DONE]\n\n");
    }, async (baseUrl) => {
      const events: Record<string, unknown>[] = [];
      await new WorkerService().handle({
        command: "generate",
        request_id: `keyless-${kind}`,
        provider: { kind, base_url: baseUrl },
        model: "local-model",
        messages: [{ role: "user", content: "hello" }],
        timeout_ms: 5_000,
      }, (event) => events.push(event));

      assert(events.some((event) => event.type === "completed"), JSON.stringify(events));
    });
  }
});

test("refreshes Ollama models through the custom pi provider", async () => {
  await withServer((request, response) => {
    assert.equal(request.url, "/api/tags");
    response.writeHead(200, { "content-type": "application/json" });
    response.end(JSON.stringify({ models: [{ name: "qwen3" }, { name: "llama3.2" }] }));
  }, async (baseUrl) => {
    const events: Record<string, unknown>[] = [];
    await new WorkerService().handle({
      command: "models-refresh",
      request_id: "models-1",
      provider: { kind: "ollama", base_url: baseUrl },
    }, (event) => events.push(event));

    assert.deepEqual(events, [{
      type: "models",
      request_id: "models-1",
      models: [
        { id: "llama3.2", display_name: "llama3.2", reasoning: false, variants: [], text_verbosity: [], context_window: 0, max_output_tokens: 4_096 },
        { id: "qwen3", display_name: "qwen3", reasoning: false, variants: [], text_verbosity: [], context_window: 0, max_output_tokens: 4_096 },
      ],
    }]);
  });
});

test("does not clamp OpenAI-compatible max_tokens against a fabricated 16k context window", async () => {
  let observedMaxTokens: unknown;
  await withServer((request, response) => {
    let body = "";
    request.setEncoding("utf8");
    request.on("data", (chunk: string) => body += chunk);
    request.on("end", () => {
      const payload = JSON.parse(body) as Record<string, unknown>;
      observedMaxTokens = payload.max_tokens;
      response.writeHead(200, { "content-type": "text/event-stream" });
      response.write('data: {"choices":[{"index":0,"delta":{"role":"assistant","content":"Done"},"finish_reason":null}]}\n\n');
      response.write('data: {"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}\n\n');
      response.end("data: [DONE]\n\n");
    });
  }, async (baseUrl) => {
    const events: Record<string, unknown>[] = [];
    // ~14k estimated tokens: previously exceeded 16_384 - 4_096 and clamped max_tokens to 1.
    const largePrompt = "word ".repeat(11_200);
    await new WorkerService().handle({
      command: "generate",
      request_id: "generate-large-1",
      provider: { kind: "open-ai-compatible", base_url: baseUrl, api_key: "integration-secret" },
      model: "local-reasoning-model",
      messages: [{ role: "user", content: largePrompt }],
      timeout_ms: 5_000,
    }, (event) => events.push(event));

    assert(events.some((event) => event.type === "completed"), JSON.stringify(events));
    assert.equal(observedMaxTokens, 4_096);
  });
});

test("applies Codex text verbosity without replacing structured output", () => {
  assert.deepEqual(
    providerPayload(
      { type: "object" },
      "high",
      { text: { format: { type: "text" } }, input: [] },
      "openai-codex-responses",
    ),
    {
      text: {
        format: { type: "json_schema", name: "response", strict: true, schema: { type: "object" } },
        verbosity: "high",
      },
      input: [],
    },
  );
  assert.throws(
    () => providerPayload(undefined, "high", {}, "anthropic-messages"),
    /text verbosity is unsupported/,
  );
});

test("does not call unreadable data a dropped connection", async (t) => {
  const original = globalThis.fetch;
  t.after(() => { globalThis.fetch = original; });
  refuseRedirects();
  for (const end of [true, false]) {
    await withServer((_request, response) => {
      response.writeHead(200, { "content-type": "text/event-stream" });
      if (end) response.end("data: {not json\n\n");
      else response.write("data: {not json\n\n");
    }, async (baseUrl) => {
      const events: Record<string, unknown>[] = [];
      await new WorkerService().handle({
        command: "generate",
        request_id: `unreadable-${end}`,
        provider: { kind: "open-ai-compatible", base_url: baseUrl, api_key: "integration-secret" },
        model: "fixture-model",
        messages: [{ role: "user", content: "hello" }],
        timeout_ms: 5_000,
      }, (event) => events.push(event));
      assert.equal(events.find((event) => event.type === "failed")?.code, "provider_invalid_response");
    });
  }
});

const PICTURE = { media_type: "image/png" as const, data: "iVBORw0KGgo=" };

/** Ask a local model about a picture and return the request it received. */
async function askAboutPicture(kind: "ollama" | "open-ai-compatible", capabilities: string[] | undefined, messages: HostMessage[]) {
  const requests: Record<string, unknown>[] = [];
  const events: Record<string, unknown>[] = [];
  await withServer((request, response) => {
    let body = "";
    request.setEncoding("utf8");
    request.on("data", (chunk: string) => body += chunk);
    request.on("end", () => {
      if (request.url === "/api/show") {
        response.writeHead(capabilities ? 200 : 404, { "content-type": "application/json" });
        response.end(JSON.stringify({ capabilities }));
        return;
      }
      requests.push(JSON.parse(body) as Record<string, unknown>);
      response.writeHead(200, { "content-type": "text/event-stream" });
      response.end('data: {"choices":[{"index":0,"delta":{"role":"assistant","content":"A cat"},"finish_reason":"stop"}]}\n\ndata: [DONE]\n\n');
    });
  }, async (baseUrl) => {
    await new WorkerService().handle({
      command: "generate",
      request_id: "picture",
      provider: { kind, base_url: baseUrl },
      model: "fixture-model",
      messages,
      timeout_ms: 5_000,
    }, (event) => events.push(event));
  });
  return { sent: requests.map((request) => JSON.stringify(request.messages)), result: events.at(-1)! };
}

test("a picture reaches a model that reads images, unchanged", async () => {
  for (const [kind, capabilities] of [["ollama", ["completion", "vision"]], ["open-ai-compatible", undefined]] as const) {
    const { sent, result } = await askAboutPicture(kind, capabilities && [...capabilities], [{ role: "user", content: "What is this?", images: [PICTURE] }]);
    assert.equal(result.type, "completed", kind);
    assert.equal(sent.length, 1);
    assert(sent[0].includes(`data:image/png;base64,${PICTURE.data}`));
    assert(sent[0].includes("What is this?"));
  }
});

test("a text-only model refuses the picture it is asked about before anything is sent", async () => {
  const { sent, result } = await askAboutPicture("ollama", ["completion"], [{ role: "user", content: "What is this?", images: [PICTURE] }]);
  assert.equal(result.type, "failed");
  assert.equal(result.code, "provider_no_images");
  assert.deepEqual(sent, []);
});

test("a text-only model can go on with a chat that holds an older picture", async () => {
  const { sent, result } = await askAboutPicture("ollama", ["completion"], [
    { role: "user", content: "What is this?", images: [PICTURE] },
    { role: "assistant", content: "A cat" },
    { role: "user", content: "Thanks. Tell me a joke." },
  ]);
  assert.equal(result.type, "completed");
  assert(!sent[0].includes(PICTURE.data));
  assert(sent[0].includes("image omitted"));
});
