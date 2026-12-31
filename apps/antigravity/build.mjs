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
// These contracts are defined by the host and checked at install.
const nothing = { type: "object", properties: {}, additionalProperties: false };
const status = {
  type: "object", additionalProperties: false, required: ["state", "billing_source"],
  properties: {
    state: { enum: ["signed-in", "signed-out", "unknown"] },
    billing_source: { enum: ["subscription-quota", "paid-usage", "unknown"] },
    billing_detail: { ...string, maxLength: 500 }, model: { ...string, maxLength: 200 },
    quota: { ...string, maxLength: 2000 },
    notes: { type: "array", maxItems: 8, items: { ...string, maxLength: 500 } },
  },
};
const action = {
  type: "object", additionalProperties: false, required: ["title", "kind"],
  properties: {
    title: { ...string, minLength: 1, maxLength: 300 }, kind: { ...string, minLength: 1, maxLength: 40 },
    command: string, paths: { type: "array", items: string }, details: { type: "object" },
  },
};
const decision = {
  type: "object", additionalProperties: false, required: ["approved"], properties: { approved: { const: true } },
};
const files = Object.fromEntries(await Promise.all(
  ["account.mjs", "acp.mjs", "environment.mjs", "sessions.mjs", "task.mjs", "worker.mjs"]
    .map(async name => [`backend/${name}`, await readFile(new URL(name, import.meta.url))])));
files["backend/cli.mjs"] = `export const executable = ${JSON.stringify(executable)};\n`;
const assets = {};
await mkdir(join(dest, "backend"), { recursive: true });
for (const [file, bytes] of Object.entries(files)) {
  await writeFile(join(dest, file), bytes);
  assets[file] = `sha256-${createHash("sha256").update(bytes).digest("hex")}`;
}
const id = "com.ma-zierl.antigravity";
const capability = name => ({ provider: id, capability: name });
const grant = (name, condition, reason) => ({
  scope: { kind: "exact-capability", ...capability(name) },
  condition, duration: { kind: "non-expiring" }, data_scope: { kind: "none" }, reason,
});
const approveReason = "Let one native Antigravity action run after you approve it. Without this permission every native action is refused.";
const description = "Send thread context to the external Google Antigravity CLI. CLI account, model, quota, native tools and hooks apply.";
await writeFile(join(dest, "app.json"), JSON.stringify({
  format_version: 1, id, version: "0.2.0", display_name: "Antigravity (external CLI)",
  description, license: "MIT", min_host_version: "0.1.0-alpha.1",
  manifest: {
    capabilities: [
      { name: "agent.run", description, effect: "external-write", input_schema: input, output_schema: output },
      { name: "agent.approve-action", description: "Approve one native action of the external Antigravity CLI.",
        effect: "destructive", input_schema: action, output_schema: decision },
      { name: "agent.account-status", description: "Ask the CLI for its login, model and quota.",
        effect: "read-only", input_schema: nothing, output_schema: status },
      { name: "agent.connect", description: "Sign the CLI in with your Google account in the browser.",
        effect: "external-write", input_schema: nothing, output_schema: status },
      { name: "agent.disconnect", description: "Sign the CLI out for every program on this computer account.",
        effect: "external-write", input_schema: nothing, output_schema: status },
    ],
    artifact_types: [{ name: "agent-transcript", description: "External agent reply", json_schema: { type: "array", items: { type: "object" } } }],
    grant_requests: [
      grant("agent.account-status", "silent", "Show the CLI's login, model and quota in Settings."),
      grant("agent.connect", "requires-approval", "Start the CLI's Google sign-in from Settings."),
      grant("agent.disconnect", "requires-approval", "Sign the CLI out from Settings."),
    ],
    surfaces: [{ name: "account", kind: "panel", title: "Account", description: "Login, model and quota of the CLI.",
      intents: ["agent.account-status", "agent.connect", "agent.disconnect"].map(capability) }],
  },
  consumer_grant_requests: [
    { holder: "chat", request: grant("agent.run", "requires-approval", description) },
    { holder: "chat", request: grant("agent.approve-action", "requires-approval", approveReason) },
  ],
  backend: { kind: "agent-worker", authority_mode: "unsandboxed", protocol_version: 2, entry: "backend/worker.mjs" },
  data: { kind: "none" }, integrity: { algorithm: "sha256", assets },
}, null, 2) + "\n");
