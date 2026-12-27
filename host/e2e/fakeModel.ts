import { createServer } from "node:http";
import { once } from "node:events";
import type { AddressInfo } from "node:net";

interface OpenReply {
  write(content: string): void;
  end(): void;
}

type ContentPart =
  | { type: "text"; text: string }
  | { type: "image_url"; image_url: { url: string } };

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
    const question = messages.findLast((message) => message.role === "user")!.content;
    const parts: ContentPart[] = typeof question === "string" ? [{ type: "text", text: question }] : question;
    const prompt = parts.map((part) => part.type === "text" ? part.text : "").join("");
    prompts.push(prompt);
    images.push(messages.flatMap(({ content }) => typeof content === "string" ? [] : content)
      .flatMap((part) => part.type === "image_url" ? [part.image_url.url] : []));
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
    /** The images sent with each of them, as `data:` addresses. */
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
