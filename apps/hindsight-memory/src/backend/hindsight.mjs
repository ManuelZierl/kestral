// Minimal Hindsight HTTP client for the endpoints this app uses. Every
// failure becomes a HindsightError with a person-readable message; nothing is
// retried or masked here.

export class HindsightError extends Error {
  constructor(message, { status = null, outage = false } = {}) {
    super(message);
    this.name = "HindsightError";
    this.status = status;
    this.outage = outage;
  }
}

const DEFAULT_TIMEOUT_MS = 20000;
const LOOPBACK = /^(localhost|127\.\d{1,3}\.\d{1,3}\.\d{1,3}|\[::1\])$/;

function bankPath(bankId) {
  return `/v1/default/banks/${encodeURIComponent(bankId)}`;
}

// `apiKey` is the owner's stored key, or null. It accompanies bank requests
// only: health and version need no key, and they may run before the owner has
// confirmed the server.
export function createHindsightClient(baseUrl, { apiKey = null, fetchImpl = fetch, timeoutMs = DEFAULT_TIMEOUT_MS } = {}) {
  const root = baseUrl.replace(/\/+$/, "");

  // No message here may quote the key, so it is checked before `fetch`, whose
  // own error for an invalid header would.
  function authorization() {
    if (apiKey === null) return {};
    if (!/^[\x21-\x7e]{1,512}$/.test(apiKey)) throw new HindsightError("The saved Hindsight API key is not valid. Save it again in this app's settings.", { status: 401 });
    const { protocol, hostname } = new URL(root);
    if (protocol !== "https:" && !LOOPBACK.test(hostname)) {
      throw new HindsightError("The Hindsight API key is sent only over https://, or over http:// to this computer. Change the server address or clear the key.", { status: 401 });
    }
    return { authorization: `Bearer ${apiKey}` };
  }

  async function request(method, path, { body, query, timeout = timeoutMs, authenticated = true } = {}) {
    const headers = { accept: "application/json", ...(body === undefined ? {} : { "content-type": "application/json" }), ...(authenticated ? authorization() : {}) };
    const url = new URL(root + path);
    for (const [key, value] of Object.entries(query ?? {})) {
      if (value === undefined || value === null) continue;
      if (Array.isArray(value)) value.forEach((entry) => url.searchParams.append(key, String(entry)));
      else url.searchParams.set(key, String(value));
    }
    let response;
    try {
      response = await fetchImpl(url, {
        method,
        headers,
        body: body === undefined ? undefined : JSON.stringify(body),
        // Consent names one server. A redirect would carry content and the
        // key to an address the owner never confirmed, so it is a failure.
        redirect: "error",
        signal: AbortSignal.timeout(timeout),
      });
    } catch (error) {
      const reason = error?.name === "TimeoutError" ? `timed out after ${timeout} ms` : error?.cause?.code ?? error?.cause?.message ?? error?.message ?? String(error);
      throw new HindsightError(`Hindsight server at ${root} is unreachable (${reason}). Check that it runs, and check its address in the app.`, { outage: true });
    }
    const raw = await response.text();
    let parsed = null;
    if (raw !== "") {
      try {
        parsed = JSON.parse(raw);
      } catch {
        if (response.ok) throw new HindsightError(`The server at ${root} did not answer like a Hindsight server. Check its address in the app.`, { status: response.status });
      }
    }
    if (response.status === 401) {
      throw new HindsightError(apiKey === null ? "Hindsight requires an API key. Save it in this app's settings under Settings → Apps." : "Hindsight refused the saved API key. Save the current key in this app's settings under Settings → Apps.", { status: 401 });
    }
    if (!response.ok) {
      // A web page is an answer from something in between, not an explanation.
      const said = parsed?.detail ?? (raw.trimStart().startsWith("<") ? "" : raw);
      const detail = (typeof said === "string" ? said : JSON.stringify(said)).slice(0, 300);
      const what = response.status >= 500 ? "had a problem" : "refused the request";
      throw new HindsightError(`The Hindsight server ${what} (HTTP ${response.status}). Check its log, then try again.${detail ? ` Details: ${detail}` : ""}`, {
        status: response.status,
        outage: response.status >= 500,
      });
    }
    return parsed;
  }

  return {
    baseUrl: root,
    health: () => request("GET", "/health", { timeout: 5000, authenticated: false }),
    version: () => request("GET", "/version", { timeout: 5000, authenticated: false }),
    upsertBank: (bankId, profile) => request("PUT", bankPath(bankId), { body: profile }),
    deleteBank: (bankId) => request("DELETE", bankPath(bankId)),
    bankConfig: (bankId) => request("GET", `${bankPath(bankId)}/config`),
    updateBankConfig: (bankId, updates) => request("PATCH", `${bankPath(bankId)}/config`, { body: { updates } }),
    llmHealth: (bankId) => request("POST", `${bankPath(bankId)}/health/llm`, { timeout: 60000 }),
    retain: (bankId, items, { operationId } = {}) =>
      request("POST", `${bankPath(bankId)}/memories`, { body: { items, async: true, ...(operationId ? { operation_id: operationId } : {}) } }),
    recall: (bankId, body) => request("POST", `${bankPath(bankId)}/memories/recall`, { body }),
    reflect: (bankId, body) => request("POST", `${bankPath(bankId)}/reflect`, { body, timeout: 120000 }),
    listMemories: (bankId, query) => request("GET", `${bankPath(bankId)}/memories/list`, { query }),
    memory: (bankId, memoryId) => request("GET", `${bankPath(bankId)}/memories/${encodeURIComponent(memoryId)}`),
    updateMemory: (bankId, memoryId, body) => request("PATCH", `${bankPath(bankId)}/memories/${encodeURIComponent(memoryId)}`, { body }),
    deleteDocument: (bankId, documentId) => request("DELETE", `${bankPath(bankId)}/documents/${encodeURIComponent(documentId)}`),
    reprocessDocument: (bankId, documentId) => request("POST", `${bankPath(bankId)}/documents/${encodeURIComponent(documentId)}/reprocess`),
    operation: (bankId, operationId) => request("GET", `${bankPath(bankId)}/operations/${encodeURIComponent(operationId)}`),
  };
}
