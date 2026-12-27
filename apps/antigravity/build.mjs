import { createHash } from "node:crypto";
import { access, mkdir, readFile, realpath, writeFile } from "node:fs/promises";
import { constants } from "node:fs";
import { isAbsolute, join } from "node:path";

const [, , binary, dest = "dist"] = process.argv;
if (!binary || !isAbsolute(binary)) throw new Error("Provide the absolute path to the official agy executable");
const executable = await realpath(binary);
await access(executable, constants.X_OK);
const string = { type: "string" };
const positive = { type: "integer", minimum: 1 };
const list = minLength => ({ type: "array", items: { ...string, minLength }, uniqueItems: true });
const input = {
  type: "object", additionalProperties: false, required: ["messages"],
  properties: {
    messages: { type: "array", minItems: 1, items: { type: "object" } },
    system_prompt: string, profile: string, model: string, reasoning: string,
    temperature: { type: "number", minimum: 0, maximum: 2 },
    max_output_tokens: { ...positive, maximum: 1000000 }, max_turns: { ...positive, maximum: 10 },
    max_payload_bytes: positive, max_duration_secs: positive,
    tools: { type: "object", additionalProperties: false,
      properties: { exclude_providers: list(1), allow_capabilities: list(3) } },
    progress: { type: "boolean" }, cancellation: { type: "boolean" },
    recursion_guard: { type: "boolean" }, credential_isolation: { type: "boolean" },
  },
};
const output = {
  type: "object", additionalProperties: false, required: ["text", "finish_reason", "turns"],
  properties: {
    text: string, reasoning: string, finish_reason: { enum: ["stop", "max-turns", "cancelled", "failed"] },
    turns: { type: "integer", minimum: 0 }, failure_reason: { type: ["string", "null"] },
  },
};
const files = {
  "backend/worker.mjs": await readFile(new URL("worker.mjs", import.meta.url)),
  "backend/cli.mjs": `export const executable = ${JSON.stringify(executable)};\n`,
};
const assets = {};
await mkdir(join(dest, "backend"), { recursive: true });
for (const [file, bytes] of Object.entries(files)) {
  await writeFile(join(dest, file), bytes);
  assets[file] = `sha256-${createHash("sha256").update(bytes).digest("hex")}`;
}
const id = "com.ma-zierl.antigravity";
const description = "Send thread context to the external Google Antigravity CLI. CLI account, model, quota, native tools and hooks apply.";
await writeFile(join(dest, "app.json"), JSON.stringify({
  format_version: 1, id, version: "0.1.0", display_name: "Antigravity (external CLI)",
  description, license: "MIT", min_host_version: "0.1.0-alpha.1",
  manifest: {
    capabilities: [{ name: "agent.run", description, effect: "external-write", input_schema: input, output_schema: output }],
    artifact_types: [{ name: "agent-transcript", description: "External agent reply", json_schema: { type: "array", items: { type: "object" } } }],
    grant_requests: [], surfaces: [],
  },
  consumer_grant_requests: [{ holder: "chat", request: {
    scope: { kind: "exact-capability", provider: id, capability: "agent.run" },
    condition: "requires-approval", duration: { kind: "non-expiring" }, data_scope: { kind: "none" },
    reason: description,
  } }],
  backend: { kind: "agent-worker", authority_mode: "unsandboxed", protocol_version: 1, entry: "backend/worker.mjs" },
  data: { kind: "none" }, integrity: { algorithm: "sha256", assets },
}, null, 2) + "\n");
