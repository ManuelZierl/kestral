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

function bankPath(bankId) {
  return `/v1/default/banks/${encodeURIComponent(bankId)}`;
}

export function createHindsightClient(baseUrl, { fetchImpl = fetch, timeoutMs = DEFAULT_TIMEOUT_MS } = {}) {
  const root = baseUrl.replace(/\/+$/, "");

  async function request(method, path, { body, query, timeout = timeoutMs } = {}) {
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
        headers: body === undefined ? { accept: "application/json" } : { accept: "application/json", "content-type": "application/json" },
        body: body === undefined ? undefined : JSON.stringify(body),
        // Consent names one server. A redirect would carry content to an
        // address the owner never confirmed, so it is a failure, not a hop.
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
    health: () => request("GET", "/health", { timeout: 5000 }),
    version: () => request("GET", "/version", { timeout: 5000 }),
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
    updateMemory: (bankId, memoryId, body) => request("PATCH", `${bankPath(bankId)}/memories/${encodeURIComponent(memoryId)}`, { body }),
    deleteDocument: (bankId, documentId) => request("DELETE", `${bankPath(bankId)}/documents/${encodeURIComponent(documentId)}`),
    reprocessDocument: (bankId, documentId) => request("POST", `${bankPath(bankId)}/documents/${encodeURIComponent(documentId)}/reprocess`),
    operation: (bankId, operationId) => request("GET", `${bankPath(bankId)}/operations/${encodeURIComponent(operationId)}`),
  };
}
