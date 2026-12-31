import { createServer } from "node:http";
import { once } from "node:events";
import type { AddressInfo } from "node:net";

interface ContentPart {
  type: string;
  text?: string;
  image_url?: { url: string };
}

/** A tool call the model makes for a prompt, and its answer to the result. */
interface ToolUse {
  /** The end of the tool's name. */
  tool: string;
  arguments: object;
  answer: (result: string) => string;
}

interface OpenReply {
  write(content: string): void;
  end(): void;
}

// A scripted OpenAI-compatible model on loopback. A reply starts at once and
// stays open until `finish` when the prompt asks for "slow" work.
export async function startFakeModel(replies: Record<string, string>) {
  const prompts: string[] = [];
  const requests: string[] = [];
  const systemPrompts: string[] = [];
  const reported: { prompt_tokens: number; completion_tokens: number }[] = [];
  const images: string[][] = [];
  const toolUses: Record<string, ToolUse> = {};
  const open = new Set<OpenReply>();
  const server = createServer(async (request, response) => {
    if (request.url !== "/v1/chat/completions") {
      response.writeHead(200, { "content-type": "application/json" });
      response.end(JSON.stringify({ data: [{ id: "scripted", context_length: 128_000 }] }));
      return;
    }
    let body = "";
    for await (const chunk of request) body += chunk;
    const { messages, tools = [] } = JSON.parse(body) as {
      messages: { role: string; content: string | ContentPart[] }[];
      tools?: { function: { name: string } }[];
    };
    const content = messages.findLast((message) => message.role === "user")!.content;
    const parts: ContentPart[] = typeof content === "string" ? [{ type: "text", text: content }] : content;
    // Without Kestral's note that names attached images for tools.
    const prompt = parts.map((part) => part.text ?? "").join("").replace(/\n\n\[attached images: .*\]$/s, "");
    prompts.push(prompt);
    requests.push(messages.flatMap(({ content }) => typeof content === "string" ? content : content?.map((part) => part.text ?? "") ?? []).join("\n\n"));
    images.push(messages.flatMap((message) => Array.isArray(message.content) ? message.content : [])
      .flatMap((part) => part.image_url?.url ?? []));
    systemPrompts.push(messages.filter((message) => message.role === "system").map((message) => message.content).join("\n"));
    const write = (delta: object, finish: string | null = null) =>
      response.write(`data: ${JSON.stringify({ choices: [{ index: 0, delta, finish_reason: finish }] })}\n\n`);
    const usage = { prompt_tokens: Math.ceil(body.length / 4), completion_tokens: 20, total_tokens: Math.ceil(body.length / 4) + 20 };
    const answer: OpenReply = {
      write: (content) => write({ content }),
      end() {
        open.delete(answer);
        write({}, "stop");
        reported.push(usage);
        response.write(`data: ${JSON.stringify({ choices: [], usage })}\n\n`);
        response.end("data: [DONE]\n\n");
      },
    };
    response.writeHead(200, { "content-type": "text/event-stream" });
    const use = Object.entries(toolUses).find(([key]) => prompt.includes(key))?.[1];
    const result = messages.at(-1)!;
    const tool = tools.find(({ function: { name } }) => use && name.endsWith(use.tool));
    if (use && tool && result.role !== "tool") {
      write({ role: "assistant", tool_calls: [{
        index: 0, id: "call-1", type: "function",
        function: { name: tool.function.name, arguments: JSON.stringify(use.arguments) },
      }] });
      write({}, "tool_calls");
      return void response.end("data: [DONE]\n\n");
    }
    const reply = use && result.role === "tool" ? use.answer(String(result.content))
      : Object.entries(replies).find(([key]) => prompt.includes(key))?.[1] ?? `Answer to: ${prompt}.`;
    write({ role: "assistant", content: reply });
    if (!/slow/i.test(prompt)) return answer.end();
    open.add(answer);
    response.on("close", () => open.delete(answer));
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  return {
    url: `http://127.0.0.1:${(server.address() as AddressInfo).port}/v1`,
    // Every request the model received, to prove that work ran once.
    prompts,
    /** All text of each request. */
    requests,
    /** The token counts of each completed answer. */
    reported,
    /** The instructions sent with each of them. */
    systemPrompts,
    /** The images sent with each of them, as data URLs. */
    images,
    /** Answers, by a part of the prompt. */
    replies,
    /** Tool calls to make, by a part of the prompt. */
    toolUses,
    say(text: string) {
      for (const reply of open) reply.write(text);
    },
    finish() {
      for (const reply of [...open]) reply.end();
    },
    async close() {
      server.closeAllConnections();
      server.close();
    },
  };
}
