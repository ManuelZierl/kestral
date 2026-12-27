import { AsyncLocalStorage } from "node:async_hooks";
export function supportsRuntime(version: string): boolean {
  const match = /^(\d+)\.(\d+)\.(\d+)/.exec(version);
  if (!match) return false;
  const [, major, minor] = match.map(Number);
  return major > 22 || (major === 22 && minor >= 19);
}

export function assertSupportedRuntime(version = process.versions.node): void {
  if (!supportsRuntime(version)) throw new Error("provider worker requires Node.js 22.19.0 or newer");
}

export function clearAmbientEnvironment(
  environment: NodeJS.ProcessEnv = process.env,
  platform = process.platform,
): void {
  for (const name of Object.keys(environment)) {
    const isWindowsRuntimeVariable = platform === "win32" && ["systemroot", "windir"].includes(name.toLowerCase());
    if (!isWindowsRuntimeVariable) delete environment[name];
  }
}

/**
 * Provider SDKs (except Bedrock's, whose HTTP client never follows redirects),
 * OAuth refresh and model discovery use the global fetch. Refusing every
 * redirect keeps request content and credentials on the host the adapter chose.
 */
export function refuseRedirects(target: { fetch: typeof fetch } = globalThis): void {
  const destinationBoundFetch = target.fetch.bind(target);
  target.fetch = async (input, init) => {
    const seen = observations.getStore();
    let response: Response;
    try {
      response = await destinationBoundFetch(input, { ...init, redirect: "error" });
    } catch (error) {
      if (seen) {
        // Node reports a refused redirect only as the cause of a fetch failure.
        const cause = error instanceof Error ? (error.cause as Error | undefined) : undefined;
        seen.fetchFailure = cause?.message === "unexpected redirect" ? "redirect" : "unreachable";
      }
      throw error;
    }
    return seen ? observeResponse(response, seen) : response;
  };
}

/** What the transport saw while one provider request ran. */
export interface ProviderObservation {
  fetchFailure?: "redirect" | "unreachable";
  status?: number;
  contentType?: string;
  bodyFailed?: boolean;
}

const observations = new AsyncLocalStorage<ProviderObservation>();

export function observeProvider<T>(seen: ProviderObservation, request: () => T): T {
  return observations.run(seen, request);
}

function observeResponse(response: Response, seen: ProviderObservation): Response {
  seen.fetchFailure = undefined;
  seen.status = response.status;
  seen.contentType = response.headers.get("content-type") ?? "";
  if (!response.body) return response;
  const reader = response.body.getReader();
  let cancelled = false;
  const body = new ReadableStream<Uint8Array>({
    async pull(controller) {
      const { done, value } = await reader.read().catch((error: unknown) => {
        seen.bodyFailed = true;
        throw error;
      });
      // A client that cannot parse the data cancels the body; that closes this
      // stream and is not a dropped connection.
      if (cancelled) return;
      if (done) controller.close();
      else controller.enqueue(value);
    },
    cancel(reason) {
      cancelled = true;
      return reader.cancel(reason);
    },
  });
  return new Response(body, response);
}

/**
 * The stable cause of a failed provider request, taken from the transport and
 * never from the provider's wording.
 */
export function providerFailureCode(seen: ProviderObservation): string {
  if (seen.fetchFailure) return `provider_${seen.fetchFailure}`;
  const status = seen.status;
  if (status === undefined) return "provider_error";
  if (status === 401 || status === 403) return "provider_auth";
  if (status === 429) return "provider_rate_limit";
  if (status >= 500) return "provider_server";
  if (status >= 400) return "provider_rejected";
  if (seen.bodyFailed) return "provider_disconnected";
  return /json|event-stream/.test(seen.contentType ?? "") ? "provider_invalid_response" : "provider_not_api";
}
