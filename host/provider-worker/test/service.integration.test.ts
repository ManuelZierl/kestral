import assert from "node:assert/strict";
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { test } from "node:test";
import { once } from "node:events";
import { refuseRedirects } from "../src/runtime.ts";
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
      assert.deepEqual(payload.stream_options, { include_usage: true });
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
    });
    const metrics = response.provider_metrics as Record<string, unknown>;
    assert.equal(typeof metrics.time_to_first_token_ms, "number");
    assert.equal(typeof metrics.total_latency_ms, "number");
    assert.ok(Number.isInteger(metrics.time_to_first_token_ms));
    assert.ok(Number.isInteger(metrics.total_latency_ms));
    assert.ok((metrics.total_latency_ms as number) >= (metrics.time_to_first_token_ms as number));
  });
});

test("asks again without the usage option when a server refuses it", async () => {
  const asked: unknown[] = [];
  await withServer((request, response) => {
    let body = "";
    request.on("data", (chunk) => body += chunk);
    request.on("end", () => {
      const { stream_options: option } = JSON.parse(body) as Record<string, unknown>;
      asked.push(option);
      if (option) {
        response.writeHead(422, { "content-type": "application/json" });
        response.end('{"error":{"message":"extra fields not permitted: stream_options"}}');
        return;
      }
      response.writeHead(200, { "content-type": "text/event-stream" });
      response.write('data: {"choices":[{"index":0,"delta":{"role":"assistant","content":"Hello"},"finish_reason":"stop"}]}\n\n');
      response.end("data: [DONE]\n\n");
    });
  }, async (baseUrl) => {
    const events: Record<string, unknown>[] = [];
    await new WorkerService().handle({
      command: "generate",
      request_id: "generate-1",
      provider: { kind: "open-ai-compatible", base_url: baseUrl },
      model: "fixture-model",
      messages: [{ role: "user", content: "hello" }],
      timeout_ms: 5_000,
    }, (event) => events.push(event));
    const completed = events.find((event) => event.type === "completed");
    assert(completed, JSON.stringify(events));
    // Nobody counted, so there is no number.
    assert.equal((completed.response as Record<string, unknown>).usage, undefined);
    assert.deepEqual(asked, [{ include_usage: true }, undefined]);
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

const PIXEL = { mime_type: "image/png", data: "iVBORw0KGgo=" };

function answer(response: ServerResponse): void {
  response.writeHead(200, { "content-type": "text/event-stream" });
  response.write('data: {"choices":[{"index":0,"delta":{"role":"assistant","content":"A cat"},"finish_reason":"stop"}]}\n\n');
  response.end("data: [DONE]\n\n");
}

test("sends images to a model that nobody described", async () => {
  let content: unknown;
  await withServer((request, response) => {
    let body = "";
    request.setEncoding("utf8");
    request.on("data", (chunk: string) => body += chunk);
    request.on("end", () => {
      content = (JSON.parse(body) as { messages: { content: unknown }[] }).messages[0]?.content;
      answer(response);
    });
  }, async (baseUrl) => {
    const events: Record<string, unknown>[] = [];
    await new WorkerService().handle({ command: "generate", request_id: "image-1", provider: { kind: "open-ai-compatible", base_url: baseUrl }, model: "custom", messages: [{ role: "user", content: "What is this?", images: [PIXEL] }] }, (event) => events.push(event));
    assert(events.some((event) => event.type === "completed"));
  });
  assert.deepEqual(content, [
    { type: "image_url", image_url: { url: "data:image/png;base64,iVBORw0KGgo=" } },
    { type: "text", text: "What is this?" },
  ]);
});

test("asks Ollama whether a model sees images and sends nothing if it does not", async () => {
  const requests: string[] = [];
  const capabilities: Record<string, string[] | undefined> = { blind: ["completion"], seeing: ["completion", "vision"], old: undefined };
  await withServer((request, response) => {
    requests.push(request.url ?? "");
    let body = "";
    request.setEncoding("utf8");
    request.on("data", (chunk: string) => body += chunk);
    request.on("end", () => {
      if (request.url !== "/api/show") return answer(response);
      const { model } = JSON.parse(body) as { model: string };
      response.writeHead(200, { "content-type": "application/json" });
      response.end(JSON.stringify({ capabilities: capabilities[model] }));
    });
  }, async (baseUrl) => {
    const service = new WorkerService();
    const events: Record<string, unknown>[] = [];
    const provider = { kind: "ollama" as const, base_url: baseUrl };
    for (const model of ["blind", "seeing", "old"]) await service.handle({ command: "model-info", request_id: model, provider, model }, (event) => events.push(event));
    assert.deepEqual(events.map((event) => event.image_input), ["unsupported", "supported", "unknown"]);

    requests.length = 0;
    events.length = 0;
    await service.handle({ command: "generate", request_id: "blind", provider, model: "blind", messages: [{ role: "user", content: "", images: [PIXEL] }] }, (event) => events.push(event));
    assert.equal(events.at(-1)?.code, "provider_images_unsupported");
    assert.deepEqual(requests, ["/api/show"]);

    // A request without images does not ask at all.
    requests.length = 0;
    await service.handle({ command: "generate", request_id: "text", provider, model: "blind", messages: [{ role: "user", content: "hi" }] }, () => undefined);
    assert.deepEqual(requests, ["/v1/chat/completions"]);
  });
});

test("learns how much a model takes from the server that runs it", async () => {
  const answers: Record<string, unknown> = {
    "/api/show": { parameters: "stop \"x\"\nnum_ctx                        8192", model_info: { "llama.context_length": 131072 } },
    "/api/ps": { models: [{ name: "loaded:latest", model: "loaded:latest", context_length: 32768 }] },
    "/v1/models": { data: [{ id: "llama-cpp", meta: { n_ctx: 16384, n_ctx_train: 262144 } }, { id: "vllm", max_model_len: 40960 }, { id: "gateway", context_length: 200000 }, { id: "silent" }, null] },
  };
  await withServer((request, response) => {
    response.writeHead(200, { "content-type": "application/json" });
    response.end(JSON.stringify(answers[request.url ?? ""]));
  }, async (baseUrl) => {
    const size = async (kind: "ollama" | "open-ai-compatible" | "openai", model: string, base_url?: string) => {
      const events: Record<string, unknown>[] = [];
      await new WorkerService().handle({ command: "model-info", request_id: "info", provider: { kind, base_url }, model }, (event) => events.push(event));
      return events[0]?.context_window;
    };
    // The size it is loaded with, then the configured one, never the trained one.
    assert.equal(await size("ollama", "loaded", baseUrl), 32768);
    assert.equal(await size("ollama", "resting", baseUrl), 8192);
    const sizes = [];
    for (const model of ["llama-cpp", "vllm", "gateway", "silent", "missing"]) sizes.push(await size("open-ai-compatible", model, baseUrl));
    assert.deepEqual(sizes, [16384, 40960, 200000, 0, 0]);
    assert.equal(await size("open-ai-compatible", "any", "http://127.0.0.1:1/v1"), 0);
    assert.equal(await size("openai", "gpt-4o"), 128000);
  });
});

test("names a request that is too long, but not every refusal", async () => {
  const cause = async (body: string) => {
    const events: Record<string, unknown>[] = [];
    await withServer((_request, response) => {
      response.writeHead(400, { "content-type": "application/json" });
      response.end(body);
    }, async (baseUrl) => {
      await new WorkerService().handle({ command: "generate", request_id: "long", provider: { kind: "open-ai-compatible", base_url: baseUrl }, model: "m", messages: [{ role: "user", content: "hi" }] }, (event) => events.push(event));
    });
    return events.at(-1)?.code;
  };
  assert.equal(await cause(JSON.stringify({ error: { message: "the request exceeds the available context size, try increasing it" } })), "provider_context_overflow");
  assert.equal(await cause(JSON.stringify({ error: { message: "unknown model" } })), "provider_error");
  assert.equal(await cause(""), "provider_error");
});

test("knows image support of catalog models without credentials", async () => {
  const ask = async (kind: "openai" | "amazon-bedrock", model: string) => {
    const events: Record<string, unknown>[] = [];
    await new WorkerService().handle({ command: "model-info", request_id: "info", provider: { kind }, model }, (event) => events.push(event));
    return events[0]?.image_input;
  };
  assert.equal(await ask("openai", "gpt-4o"), "supported");
  assert.equal(await ask("openai", "o3-mini"), "unsupported");
  assert.equal(await ask("openai", "not-listed"), "unknown");
  assert.equal(await ask("amazon-bedrock", "not-listed"), "unknown");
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
        { id: "llama3.2", display_name: "llama3.2", reasoning: false, variants: [], text_verbosity: [], image_input: "unknown", context_window: 0, max_output_tokens: 4_096 },
        { id: "qwen3", display_name: "qwen3", reasoning: false, variants: [], text_verbosity: [], image_input: "unknown", context_window: 0, max_output_tokens: 4_096 },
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
