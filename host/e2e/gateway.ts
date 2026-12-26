import { createServer, request as httpRequest, type IncomingMessage, type ServerResponse } from "node:http";
import type { AddressInfo, Socket } from "node:net";
import { readFile } from "node:fs/promises";
import { once } from "node:events";
import { extname, join, normalize } from "node:path";
import { fileURLToPath } from "node:url";

const types: Record<string, string> = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript",
  ".css": "text/css",
  ".png": "image/png",
  ".svg": "image/svg+xml",
  ".json": "application/json",
  ".webmanifest": "application/manifest+json",
};

/** The policy the guide tells operators to send with the client's files. */
async function documentedPolicy(): Promise<string> {
  const guide = await readFile(fileURLToPath(new URL("../../docs/deployment-modes.md", import.meta.url)), "utf8");
  const policies = [...guide.matchAll(/^ *Content-Security-Policy "([^"]+)"$/gm)];
  if (policies.length !== 1) throw new Error(`expected one Content-Security-Policy in the guide, found ${policies.length}`);
  return policies[0][1];
}

// One browser origin, as a deployment has: the built client plus a proxy for
// `/api/`. `cut` drops every connection and refuses new ones, which is what a
// page sees when a phone changes networks or is suspended.
export async function startGateway(staticRoot: string, port: number) {
  const policy = await documentedPolicy();
  let backend: string | undefined;
  let down = false;
  const sockets = new Set<Socket>();
  const server = createServer((request, response) => {
    if (request.url!.startsWith("/api/")) return proxy(request, response);
    void serve(request, response);
  });
  // As long as nginx keeps an idle connection. Node's own 5 seconds are so short
  // that a browser often reuses one that is just closing and loses the request.
  server.keepAliveTimeout = 75_000;
  server.on("connection", (socket) => {
    if (down) return socket.destroy();
    sockets.add(socket);
    socket.on("close", () => sockets.delete(socket));
  });

  function proxy(request: IncomingMessage, response: ServerResponse) {
    const upstream = httpRequest(
      new URL(request.url!, backend),
      // No connection reuse: a pooled socket may belong to a stopped backend.
      { method: request.method, headers: request.headers, agent: false },
      (answer) => {
        response.writeHead(answer.statusCode!, answer.headers);
        answer.pipe(response);
      },
    );
    upstream.on("error", () => {
      if (!response.headersSent) response.writeHead(502, { "content-type": "text/html" });
      response.end();
    });
    // Like common proxies: a client that goes away ends the upstream request.
    response.on("close", () => {
      if (!response.writableFinished) upstream.destroy();
    });
    request.pipe(upstream);
  }

  async function serve(request: IncomingMessage, response: ServerResponse) {
    const path = normalize(decodeURIComponent(new URL(request.url!, "http://localhost").pathname));
    const file = extname(path) ? path : "/index.html";
    try {
      const body = await readFile(join(staticRoot, file));
      response.writeHead(200, {
        "content-type": types[extname(file)] ?? "application/octet-stream",
        "content-security-policy": policy,
      });
      response.end(body);
    } catch {
      response.writeHead(404).end();
    }
  }

  server.listen(port, "127.0.0.1");
  await once(server, "listening");
  return {
    port: (server.address() as AddressInfo).port,
    connect(url: string) {
      backend = url;
    },
    cut() {
      down = true;
      for (const socket of sockets) socket.destroy();
    },
    restore() {
      down = false;
    },
    async close() {
      server.closeAllConnections();
      server.close();
    },
  };
}
