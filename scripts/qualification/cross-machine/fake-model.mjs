// Scripted OpenAI-compatible model for the cross-machine qualification.
//
// It runs on machine A's loopback, where an owner would run a local model
// server. Replies are deterministic, so the qualification proves transport,
// permissions and file authority. It says nothing about real model quality.
import { createServer } from "node:http";

const MODEL = "scripted-qualification";
const [bind = "127.0.0.1", port = "11434"] = (process.argv[2] ?? "").split(":").filter(Boolean);

function text(content) {
  if (typeof content === "string") return content;
  if (!Array.isArray(content)) return "";
  return content.map((part) => (typeof part?.text === "string" ? part.text : "")).join("");
}

/** The file text from a File Broker `file.read` result, wherever it is nested. alpha.1 shows it as Base64. */
function brokeredText(toolContent) {
  const plain = toolContent.match(/"content_text"\s*:\s*("(?:[^"\\]|\\.)*")/)?.[1];
  if (plain !== undefined) return JSON.parse(plain).trim();
  const encoded = toolContent.match(/"content_base64"\s*:\s*"([^"]*)"/)?.[1];
  return encoded === undefined ? null : Buffer.from(encoded, "base64").toString("utf8").trim();
}

export function reply(request) {
  const messages = Array.isArray(request.messages) ? request.messages : [];
  const last = messages.at(-1);
  if (last?.role === "tool") {
    const contents = brokeredText(text(last.content));
    return { content: contents === null ? `The tool returned: ${text(last.content)}` : `The brokered file says: ${contents}` };
  }
  const readTool = (request.tools ?? []).find((tool) => /file[._-]?read/i.test(tool?.function?.name ?? ""));
  const user = text(messages.findLast((message) => message.role === "user")?.content);
  const relativePath = user.match(/Read (\S+) from the registered folder/)?.[1];
  if (relativePath) {
    const resourceId = readTool?.function?.parameters?.properties?.resource_id?.enum?.[0];
    if (!resourceId) return { content: "No file tool is available." };
    return { toolCall: { name: readTool.function.name, arguments: { resource_id: resourceId, relative_path: relativePath } } };
  }
  if (/Suggest exactly one concrete next task/.test(messages.map((message) => text(message.content)).join("\n"))) {
    return { content: "Label the seed trays" };
  }
  return { content: `Scripted reply to: ${user.slice(-200)}` };
}

function chunks(outcome) {
  const base = { id: "chatcmpl-qualification", object: "chat.completion.chunk", created: 0, model: MODEL };
  const delta = outcome.toolCall
    ? { role: "assistant", tool_calls: [{ index: 0, id: "call_qualification", type: "function", function: { name: outcome.toolCall.name, arguments: JSON.stringify(outcome.toolCall.arguments) } }] }
    : { role: "assistant", content: outcome.content };
  return [
    { ...base, choices: [{ index: 0, delta, finish_reason: null }] },
    { ...base, choices: [{ index: 0, delta: {}, finish_reason: outcome.toolCall ? "tool_calls" : "stop" }] },
    { ...base, choices: [], usage: { prompt_tokens: 1, completion_tokens: 1, total_tokens: 2 } },
  ];
}

const server = createServer(async (request, response) => {
  if (request.method === "GET" && request.url === "/v1/models") {
    response.setHeader("Content-Type", "application/json");
    response.end(JSON.stringify({ object: "list", data: [{ id: MODEL, object: "model" }] }));
    return;
  }
  if (request.method !== "POST" || request.url !== "/v1/chat/completions") {
    response.writeHead(404).end();
    return;
  }
  let body = "";
  for await (const chunk of request) body += chunk;
  const parsed = JSON.parse(body);
  const outcome = reply(parsed);
  console.log(JSON.stringify({ tools: (parsed.tools ?? []).map((tool) => tool.function?.name), outcome }));
  response.writeHead(200, { "Content-Type": "text/event-stream" });
  for (const chunk of chunks(outcome)) response.write(`data: ${JSON.stringify(chunk)}\n\n`);
  response.end("data: [DONE]\n\n");
});

server.listen(Number(port), bind, () => console.log(`scripted model on http://${bind}:${port}/v1`));
