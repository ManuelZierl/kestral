// A Streamable HTTP MCP server that asks for a sign-in, with its own
// authorization server. Test-only, no dependencies: Rust tests and the browser
// suite drive it. `POST /control` changes answers, `GET /state` shows what
// happened. It checks what a client must send and refuses everything else.
import { createHash, randomUUID } from "node:crypto";
import { createServer } from "node:http";

const TOOLS = [
  { name: "whoami", description: "The account of the sign-in", inputSchema: { type: "object", properties: {}, additionalProperties: false } },
  { name: "write_note", description: "Write a note", inputSchema: { type: "object", properties: { text: { type: "string" } }, required: ["text"], additionalProperties: false } },
];

const clients = new Map();
const codes = new Map();
/** Access token → { account, scopes, resource, ends, family }. */
const access = new Map();
/** Refresh token → { account, scopes, resource, client, family, used }. */
const refresh = new Map();
const seen = { registrations: 0, refreshes: 0, revoked: [], authorizations: [], calls: [] };
let control = { resource: {}, server: {}, lifetime: 3600, deny_tokens: false, fail_revocation: false, headers: true, register: {} };

const html = (response, status, body) => {
  response.writeHead(status, { "content-type": "text/html; charset=utf-8" });
  response.end(`<!doctype html><meta name="viewport" content="width=device-width"><title>Example sign-in</title>${body}`);
};
const json = (response, status, body, headers = {}) => {
  response.writeHead(status, { "content-type": "application/json", ...headers });
  response.end(JSON.stringify(body));
};
const escape = (text) => String(text).replace(/[&<>"]/g, (character) => `&#${character.charCodeAt(0)};`);

function issue(grant) {
  const token = `access-${randomUUID()}`;
  const next = `refresh-${randomUUID()}`;
  access.set(token, { ...grant, ends: Date.now() + control.lifetime * 1000 });
  refresh.set(next, { ...grant, used: false });
  return { access_token: token, token_type: "Bearer", expires_in: control.lifetime, refresh_token: next, scope: grant.scopes.join(" ") };
}

/** Ends every token that came from one sign-in. */
function end(family) {
  for (const store of [access, refresh]) for (const [token, grant] of store) if (grant.family === family) store.delete(token);
}

/** The client of a token request, or null when it does not prove itself. */
function clientOf(request, form) {
  const [scheme, value = ""] = (request.headers.authorization ?? "").split(" ");
  const [id, secret] = scheme === "Basic"
    ? Buffer.from(value, "base64").toString().split(":").map(decodeURIComponent)
    : [form.get("client_id"), form.get("client_secret") ?? undefined];
  const client = clients.get(id);
  return client && client.client_secret === secret ? client : null;
}

export async function startOAuthServer(port = 0) {
  const server = createServer(async (request, response) => {
    const origin = `http://127.0.0.1:${server.address().port}`;
    const issuer = `${origin}/login`;
    const resource = `${origin}/mcp`;
    const url = new URL(request.url, origin);
    let body = "";
    for await (const chunk of request) body += chunk;
    const form = new URLSearchParams(body);
    const refuse = (error, description) => json(response, 400, { error, error_description: description });

    switch (`${request.method} ${url.pathname}`) {
      case "POST /control":
        control = { ...control, ...JSON.parse(body) };
        return json(response, 200, {});
      case "GET /state":
        return json(response, 200, { ...seen, sign_ins: new Set([...refresh.values()].map(({ family }) => family)).size });
      case "GET /.well-known/oauth-protected-resource/mcp":
        return json(response, 200, { resource, authorization_servers: [issuer], scopes_supported: ["notes:read", "notes:write"], ...control.resource });
      case "GET /.well-known/oauth-authorization-server/login":
        return json(response, 200, {
          issuer, authorization_endpoint: `${issuer}/authorize`, token_endpoint: `${issuer}/token`,
          registration_endpoint: `${issuer}/register`, revocation_endpoint: `${issuer}/revoke`,
          code_challenge_methods_supported: ["S256"], token_endpoint_auth_methods_supported: ["none", "client_secret_basic"],
          authorization_response_iss_parameter_supported: true, ...control.server,
        });
      case "POST /login/register": {
        const wanted = JSON.parse(body);
        if (!wanted.redirect_uris?.length) return refuse("invalid_redirect_uri");
        seen.registrations += 1;
        const secret = wanted.token_endpoint_auth_method === "none" ? {} : { client_secret: `secret-${randomUUID()}` };
        const client = { ...wanted, client_id: `client-${randomUUID()}`, ...secret, ...control.register };
        clients.set(client.client_id, client);
        return json(response, 201, client);
      }
      case "GET /login/authorize": {
        const asked = Object.fromEntries(url.searchParams);
        const client = clients.get(asked.client_id);
        // Never send a browser to an address that was not registered.
        if (!client?.redirect_uris.includes(asked.redirect_uri)) return html(response, 400, "<p>Unknown program.</p>");
        if (asked.response_type !== "code" || asked.code_challenge_method !== "S256" || !asked.code_challenge || asked.resource !== (control.resource.resource ?? resource) || !asked.state) {
          return html(response, 400, "<p>Incomplete request.</p>");
        }
        seen.authorizations.push({ scope: asked.scope ?? "", client: asked.client_id });
        return html(response, 200, `<h1>${escape(client.client_name)} wants to use your notes</h1><p>${escape(asked.scope ?? "")}</p>
          <form method="post"><input type="hidden" name="request" value="${escape(url.search)}">
          <label>Account <input name="account" value="ada"></label>
          <button name="answer" value="allow">Allow</button> <button name="answer" value="deny">Deny</button></form>`);
      }
      case "POST /login/authorize": {
        const asked = Object.fromEntries(new URLSearchParams(form.get("request")));
        const back = new URL(asked.redirect_uri);
        back.searchParams.set("state", asked.state);
        back.searchParams.set("iss", issuer);
        if (form.get("answer") === "allow") {
          const code = randomUUID();
          codes.set(code, { asked, account: form.get("account") });
          back.searchParams.set("code", code);
        } else {
          back.searchParams.set("error", "access_denied");
          back.searchParams.set("error_description", "The account owner said no.");
        }
        response.writeHead(303, { location: back.href });
        return response.end();
      }
      case "POST /login/token": {
        const client = clientOf(request, form);
        if (!client) return json(response, 401, { error: "invalid_client" });
        if (form.get("resource") !== (control.resource.resource ?? resource)) return refuse("invalid_target");
        if (control.deny_tokens) return refuse("invalid_grant", "Withdrawn");
        if (form.get("grant_type") === "authorization_code") {
          const { asked, account } = codes.get(form.get("code")) ?? {};
          codes.delete(form.get("code"));
          const challenge = createHash("sha256").update(form.get("code_verifier") ?? "").digest("base64url");
          if (!asked || asked.client_id !== client.client_id || asked.redirect_uri !== form.get("redirect_uri") || asked.code_challenge !== challenge) {
            return refuse("invalid_grant", "The code does not match.");
          }
          return json(response, 200, issue({ account, scopes: (asked.scope ?? "").split(" ").filter(Boolean), client: client.client_id, family: randomUUID() }));
        }
        const old = refresh.get(form.get("refresh_token"));
        if (!old || old.client !== client.client_id) return refuse("invalid_grant");
        // A rotated token that comes back was stolen or sent twice.
        if (old.used) {
          end(old.family);
          return refuse("invalid_grant", "Used twice");
        }
        old.used = true;
        seen.refreshes += 1;
        const { account, scopes, family } = old;
        return json(response, 200, issue({ account, scopes, client: client.client_id, family }));
      }
      case "POST /login/revoke": {
        if (control.fail_revocation) return json(response, 503, {});
        const token = form.get("token");
        const grant = access.get(token) ?? refresh.get(token);
        seen.revoked.push(form.get("token_type_hint"));
        if (grant) end(grant.family);
        response.writeHead(200);
        return response.end();
      }
      case "DELETE /mcp":
        response.writeHead(200);
        return response.end();
      case "POST /mcp": {
        const grant = access.get((request.headers.authorization ?? "").replace(/^Bearer /, ""));
        if (!grant || grant.ends < Date.now()) {
          return json(response, 401, {}, control.headers ? {
            "www-authenticate": `Bearer resource_metadata="${control.metadata_url ?? `${origin}/.well-known/oauth-protected-resource/mcp`}", scope="notes:read"`,
          } : {});
        }
        const { id, method, params } = JSON.parse(body);
        if (id === undefined) {
          response.writeHead(202);
          return response.end();
        }
        const answer = (result) => json(response, 200, { jsonrpc: "2.0", id, result });
        if (method === "initialize") return answer({ protocolVersion: params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: "notes", version: "1" } });
        if (method === "tools/list") return answer({ tools: TOOLS });
        seen.calls.push({ tool: params.name, account: grant.account });
        if (params.name === "write_note" && !grant.scopes.includes("notes:write")) {
          return json(response, 403, {}, { "www-authenticate": 'Bearer error="insufficient_scope", scope="notes:read notes:write"' });
        }
        return answer({ content: [{ type: "text", text: params.name === "whoami" ? grant.account : "Written" }] });
      }
      default:
        return json(response, 404, {});
    }
  });
  await new Promise((resolve) => server.listen(port, "127.0.0.1", resolve));
  return { url: `http://127.0.0.1:${server.address().port}`, close: () => { server.closeAllConnections(); server.close(); } };
}

if (process.argv[1] === import.meta.filename) {
  const { url } = await startOAuthServer(Number(process.argv[2] ?? 0));
  console.log(url);
  // Ends with the test that started it.
  process.stdin.resume().on("end", () => process.exit());
}
