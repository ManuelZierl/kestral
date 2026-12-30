import { createServer } from "node:http";
import { once } from "node:events";
import type { AddressInfo } from "node:net";

interface ContentPart {
  type: string;
  text?: string;
  image_url?: { url: string };
}

interface OpenReply {
  write(content: string): void;
  end(): void;
}

// A scripted OpenAI-compatible model on loopback. A reply starts at once and
// stays open until `finish` when the prompt asks for "slow" work.
export async function startFakeModel(replies: Record<string, string>) {
  const prompts: string[] = [];
  const systemPrompts: string[] = [];
  const images: string[][] = [];
  const open = new Set<OpenReply>();
  const server = createServer(async (request, response) => {
    if (request.url !== "/v1/chat/completions") {
      response.writeHead(200, { "content-type": "application/json" });
      response.end(JSON.stringify({ data: [{ id: "scripted" }] }));
      return;
    }
    let body = "";
    for await (const chunk of request) body += chunk;
    const messages = JSON.parse(body).messages as { role: string; content: string | ContentPart[] }[];
    const content = messages.findLast((message) => message.role === "user")!.content;
    const parts: ContentPart[] = typeof content === "string" ? [{ type: "text", text: content }] : content;
    const prompt = parts.map((part) => part.text ?? "").join("");
    prompts.push(prompt);
    images.push(messages.flatMap((message) => typeof message.content === "string" ? [] : message.content)
      .flatMap((part) => part.image_url?.url ?? []));
    systemPrompts.push(messages.filter((message) => message.role === "system").map((message) => message.content).join("\n"));
    const write = (delta: object, finish: string | null = null) =>
      response.write(`data: ${JSON.stringify({ choices: [{ index: 0, delta, finish_reason: finish }] })}\n\n`);
    const answer: OpenReply = {
      write: (content) => write({ content }),
      end() {
        open.delete(answer);
        write({}, "stop");
        response.end("data: [DONE]\n\n");
      },
    };
    response.writeHead(200, { "content-type": "text/event-stream" });
    const reply = Object.entries(replies).find(([key]) => prompt.includes(key))?.[1] ?? `Answer to: ${prompt}.`;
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
    /** The instructions sent with each of them. */
    systemPrompts,
    /** The images sent with each of them, as data URLs. */
    images,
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
