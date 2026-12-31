import { createModels, createProvider, getSupportedThinkingLevels, type Api, type AuthContext, type Credential, type CredentialStore, type Model, type Models, type OAuthAuth, type OAuthCredential, type Provider, type ThinkingLevel } from "@earendil-works/pi-ai";
import { openAICompletionsApi } from "@earendil-works/pi-ai/api/openai-completions.lazy";
import { amazonBedrockProvider } from "@earendil-works/pi-ai/providers/amazon-bedrock";
import { anthropicProvider } from "@earendil-works/pi-ai/providers/anthropic";
import { googleProvider } from "@earendil-works/pi-ai/providers/google";
import { githubCopilotProvider } from "@earendil-works/pi-ai/providers/github-copilot";
import { mistralProvider } from "@earendil-works/pi-ai/providers/mistral";
import { openaiProvider } from "@earendil-works/pi-ai/providers/openai";
import { openaiCodexProvider } from "@earendil-works/pi-ai/providers/openai-codex";
import { openrouterProvider } from "@earendil-works/pi-ai/providers/openrouter";
// pi-ai's lazy wrappers deliberately hide these imports from bundlers. The worker is
// a standalone bundle without node_modules, so materialize the same adapters here.
import { anthropicOAuth } from "../../node_modules/@earendil-works/pi-ai/dist/utils/oauth/anthropic.js";
import { githubCopilotOAuth } from "../../node_modules/@earendil-works/pi-ai/dist/utils/oauth/github-copilot.js";
import { openaiCodexOAuth } from "../../node_modules/@earendil-works/pi-ai/dist/utils/oauth/openai-codex.js";
import { validateOAuthCredential, type OAuthProviderConfig, type ImageInput, type ProviderConfig, type TextVerbosity } from "./protocol.ts";

const NO_AMBIENT_AUTH: AuthContext = { env: async () => undefined, fileExists: async () => false };
/** The price of a model nobody described: unknown, not free. */
const UNKNOWN_COST = { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 };
// pi-ai replaces images with a text note for models without "image". For a model
// nobody described, the provider has to answer whether it accepts them.
const UNDESCRIBED_INPUT: Model<Api>["input"] = ["text", "image"];
const DISCOVERY_MODEL = "__kestral_discovery__";
const TEXT_VERBOSITY_LEVELS: TextVerbosity[] = ["low", "medium", "high"];

function conservativeModel(provider: Provider, id: string, baseUrl?: string): Model<Api> {
  const template = provider.getModels()[0];
  if (!template) throw new Error(`provider ${provider.id} has no known API for custom model ${id}`);
  // Leave contextWindow as 0 when the model's real window is unknown so pi-ai does not
  // clamp max_tokens down against a guessed 16k limit (which shrinks to 1 token around 12k).
  return { id, name: id, api: template.api, provider: provider.id, baseUrl: baseUrl ?? provider.baseUrl ?? template.baseUrl, reasoning: false, input: UNDESCRIBED_INPUT, cost: UNKNOWN_COST, contextWindow: 0, maxTokens: 4_096 };
}

// Local servers such as Ollama need no key, but pi-ai refuses to send a request
// without one. A request that carries the profile's own key overrides this.
const KEYLESS_API_KEY = "unused";

function customOpenAiProvider(config: ProviderConfig, modelId: string): Provider<"openai-completions"> {
  const baseUrl = config.base_url ?? (config.kind === "ollama" ? "http://127.0.0.1:11434/v1" : undefined);
  if (!baseUrl) throw new Error("open-ai-compatible requires provider.base_url");
  // Leave contextWindow as 0 when the server's real window is unknown so pi-ai does not
  // clamp max_tokens down against a guessed 16k limit (which shrinks to 1 token around 12k).
  const model: Model<"openai-completions"> = { id: modelId, name: modelId, api: "openai-completions", provider: config.kind, baseUrl, reasoning: false, input: UNDESCRIBED_INPUT, cost: UNKNOWN_COST, contextWindow: 0, maxTokens: 4_096, compat: { supportsStore: false, supportsDeveloperRole: false, supportsReasoningEffort: false, maxTokensField: "max_tokens" } };
  return createProvider({
    id: config.kind,
    name: config.kind,
    baseUrl,
    models: [model],
    refreshModels: async () => discoverOpenAiCompatibleModels(config, model),
    api: openAICompletionsApi(),
    auth: { apiKey: { name: "Request API key", resolve: async () => ({ auth: { apiKey: KEYLESS_API_KEY } }) } },
  });
}

function discoveredModel(template: Model<"openai-completions">, id: string): Model<"openai-completions"> {
  return { ...template, id, name: id };
}

async function discoverOpenAiCompatibleModels(
  config: ProviderConfig,
  template: Model<"openai-completions">,
): Promise<Model<"openai-completions">[]> {
  const configuredBase = config.base_url ?? "http://127.0.0.1:11434";
  const url = config.kind === "ollama"
    ? `${ollamaRoot(config)}/api/tags`
    : `${configuredBase.replace(/\/$/, "")}/models`;
  const headers = new Headers({ accept: "application/json" });
  if (config.api_key) headers.set("authorization", `Bearer ${config.api_key}`);
  const response = await fetch(url, { headers, redirect: "error", signal: AbortSignal.timeout(15_000) });
  if (!response.ok) throw new Error(`model discovery returned HTTP ${response.status}`);
  const body: unknown = await response.json();
  if (typeof body !== "object" || body === null || Array.isArray(body)) throw new Error("model discovery response must be an object");
  const records = config.kind === "ollama"
    ? (body as Record<string, unknown>).models
    : (body as Record<string, unknown>).data;
  if (!Array.isArray(records)) throw new Error("model discovery response has no model array");
  const ids = records.map((record) => {
    if (typeof record !== "object" || record === null || Array.isArray(record)) throw new Error("model discovery returned an invalid model");
    const value = config.kind === "ollama"
      ? (record as Record<string, unknown>).name
      : (record as Record<string, unknown>).id;
    if (typeof value !== "string" || value.length === 0) throw new Error("model discovery returned a model without an id");
    return value;
  });
  return [...new Set(ids)].sort().map((id) => discoveredModel(template, id));
}

function withBundledOAuth(provider: Provider, oauth: OAuthAuth): Provider {
  return { ...provider, auth: { ...provider.auth, oauth } };
}

function builtinProvider(config: ProviderConfig): Provider {
  switch (config.kind) {
    case "openai": return openaiProvider();
    case "openai-codex": return withBundledOAuth(openaiCodexProvider(), openaiCodexOAuth);
    case "anthropic": return withBundledOAuth(anthropicProvider(), anthropicOAuth);
    case "github-copilot": return withBundledOAuth(githubCopilotProvider(), githubCopilotOAuth);
    case "openrouter": return openrouterProvider();
    case "google": return googleProvider();
    case "mistral": return mistralProvider();
    case "amazon-bedrock": return amazonBedrockProvider();
    default: throw new Error(`provider ${config.kind} is not built in`);
  }
}

export function oauthAdapter(config: OAuthProviderConfig): OAuthAuth | undefined {
  return builtinProvider(config).auth.oauth;
}

function validateBedrockConfig(config: ProviderConfig): void {
  if (config.kind !== "amazon-bedrock") return;
  const env = config.env ?? {};
  const fileBacked = ["AWS_PROFILE", "AWS_CONFIG_FILE", "AWS_SHARED_CREDENTIALS_FILE", "AWS_WEB_IDENTITY_TOKEN_FILE"];
  if (fileBacked.some((name) => env[name] !== undefined)) throw new Error("amazon-bedrock file-backed credentials are not permitted");
  const staticCredentials = Boolean(env.AWS_ACCESS_KEY_ID && env.AWS_SECRET_ACCESS_KEY);
  const bearer = Boolean(config.api_key || env.AWS_BEARER_TOKEN_BEDROCK);
  const skipAuth = env.AWS_BEDROCK_SKIP_AUTH === "1";
  if (!staticCredentials && !bearer && !skipAuth) throw new Error("amazon-bedrock requires explicit request credentials or AWS_BEDROCK_SKIP_AUTH=1");
}

export class RequestCredentialStore implements CredentialStore {
  readonly #credentials = new Map<string, Credential>();
  readonly #chains = new Map<string, Promise<void>>();

  constructor(providerId: string, credential?: OAuthCredential) {
    if (credential) this.#credentials.set(providerId, validateOAuthCredential(credential));
  }

  #enqueue<T>(providerId: string, task: () => Promise<T>): Promise<T> {
    const previous = this.#chains.get(providerId) ?? Promise.resolve();
    const operation = (async () => {
      await previous.catch(() => undefined);
      return task();
    })();
    this.#chains.set(providerId, operation.then(() => undefined, () => undefined));
    return operation;
  }

  async read(providerId: string): Promise<Credential | undefined> {
    return this.#credentials.get(providerId);
  }

  modify(providerId: string, update: (current: Credential | undefined) => Promise<Credential | undefined>): Promise<Credential | undefined> {
    return this.#enqueue(providerId, async () => {
      const current = this.#credentials.get(providerId);
      const proposed = await update(current);
      if (proposed !== undefined) {
        if (proposed.type !== "oauth") throw new Error("request credential store accepts only OAuth credentials");
        this.#credentials.set(providerId, validateOAuthCredential(proposed, "OAuth provider credential"));
      }
      return this.#credentials.get(providerId);
    });
  }

  delete(providerId: string): Promise<void> {
    return this.#enqueue(providerId, async () => {
      this.#credentials.delete(providerId);
    });
  }
}

function canonicalJson(value: unknown): string {
  const sort = (entry: unknown): unknown => {
    if (Array.isArray(entry)) return entry.map(sort);
    if (typeof entry !== "object" || entry === null) return entry;
    return Object.fromEntries(Object.entries(entry).sort(([left], [right]) => left.localeCompare(right)).map(([key, child]) => [key, sort(child)]));
  };
  return JSON.stringify(sort(value));
}

/** Whether a cost calculated for this model means anything. */
export function hasPrice(model: Model<Api>): boolean {
  return model.cost !== UNKNOWN_COST && model.cost.input >= 0 && model.cost.output >= 0;
}

export interface ProviderScope {
  models: Models;
  providerId: string;
  model?: Model<Api>;
  credentialStore: RequestCredentialStore;
  updatedCredential(): Promise<OAuthCredential | undefined>;
}

export type ProviderFactory = (config: ProviderConfig) => Provider;

function providerScope(models: Models, providerId: string, credentialStore: RequestCredentialStore, initial?: OAuthCredential, model?: Model<Api>): ProviderScope {
  const initialJson = initial === undefined ? undefined : canonicalJson(initial);
  return {
    models,
    providerId,
    credentialStore,
    ...(model ? { model } : {}),
    updatedCredential: async () => {
      const current = await credentialStore.read(providerId);
      if (current?.type !== "oauth" || canonicalJson(current) === initialJson) return undefined;
      return validateOAuthCredential(current, "OAuth provider credential");
    },
  };
}

export function createProviderScope(config: ProviderConfig, modelId?: string, providerFactory: ProviderFactory = builtinProvider): ProviderScope {
  validateBedrockConfig(config);
  if (config.kind === "ollama" || config.kind === "open-ai-compatible") {
    const provider = customOpenAiProvider(config, modelId ?? DISCOVERY_MODEL);
    if (config.oauth_credential) throw new Error(`provider ${config.kind} does not support OAuth credentials`);
    const credentialStore = new RequestCredentialStore(provider.id);
    const models = createModels({ authContext: NO_AMBIENT_AUTH, credentials: credentialStore });
    models.setProvider(provider);
    return providerScope(models, provider.id, credentialStore, undefined, provider.getModels()[0]);
  }
  let provider = providerFactory(config);
  if (config.oauth_credential && !provider.auth.oauth) throw new Error(`provider ${config.kind} does not support OAuth credentials`);
  const credentialStore = new RequestCredentialStore(provider.id, config.oauth_credential);
  const models = createModels({ authContext: NO_AMBIENT_AUTH, credentials: credentialStore });
  let selected = modelId ? provider.getModels().find((model) => model.id === modelId) : undefined;
  if (selected && config.base_url) selected = { ...selected, baseUrl: config.base_url };
  if (!selected && modelId) selected = conservativeModel(provider, modelId, config.base_url);
  if (selected && !provider.getModels().some((model) => model.id === selected?.id && model.baseUrl === selected?.baseUrl)) {
    provider = createProvider({ id: provider.id, name: provider.name, baseUrl: provider.baseUrl, headers: provider.headers, auth: provider.auth, models: [...provider.getModels().filter((model) => model.id !== selected?.id), selected], api: { stream: (model, context, options) => providerFactory(config).stream(model, context, options), streamSimple: (model, context, options) => providerFactory(config).streamSimple(model, context, options) } });
  }
  models.setProvider(provider);
  return providerScope(models, provider.id, credentialStore, config.oauth_credential, selected);
}

export function normalizedModels(scope: ProviderScope) {
  return scope.models.getModels(scope.providerId).filter((model) => model.id !== DISCOVERY_MODEL).map((model) => ({
    id: model.id,
    display_name: model.name,
    reasoning: model.reasoning,
    variants: getSupportedThinkingLevels(model).filter((level): level is ThinkingLevel => level !== "off"),
    text_verbosity: model.api === "openai-codex-responses" ? TEXT_VERBOSITY_LEVELS : [],
    context_window: model.contextWindow,
    image_input: catalogImageInput(model),
    max_output_tokens: model.maxTokens,
  }));
}

function catalogImageInput(model: Model<Api>): ImageInput {
  if (model.input === UNDESCRIBED_INPUT) return "unknown";
  return model.input.includes("image") ? "supported" : "unsupported";
}

export interface ModelInfo {
  image_input: ImageInput;
  /** Tokens one request may hold with its reply; 0 when nobody says. */
  context_window: number;
  max_output_tokens: number;
}

const UNKNOWN_MODEL: ModelInfo = { image_input: "unknown", context_window: 0, max_output_tokens: 0 };

/** What is known of a model: from pi-ai's catalog, or from a server that says it. */
export async function modelInfo(config: ProviderConfig, modelId: string, signal?: AbortSignal): Promise<ModelInfo> {
  if (config.kind === "ollama") return ollamaModelInfo(config, modelId, signal);
  if (config.kind === "open-ai-compatible") return { ...UNKNOWN_MODEL, context_window: await serverContextWindow(config, modelId, signal) };
  const model = builtinProvider(config).getModels().find((entry) => entry.id === modelId);
  return model
    ? { image_input: catalogImageInput(model), context_window: model.contextWindow, max_output_tokens: model.maxTokens }
    : UNKNOWN_MODEL;
}

/** Whether a model accepts images. */
export async function imageInput(config: ProviderConfig, modelId: string, signal?: AbortSignal): Promise<ImageInput> {
  if (config.kind === "open-ai-compatible") return "unknown";
  if (config.kind === "ollama") return ollamaImageInput(await showOllamaModel(config, modelId, signal));
  return (await modelInfo(config, modelId, signal)).image_input;
}

function showOllamaModel(config: ProviderConfig, model: string, signal?: AbortSignal) {
  return askServer(config, `${ollamaRoot(config)}/api/show`, { model }, signal);
}

function ollamaImageInput(shown: Record<string, unknown> | undefined): ImageInput {
  // Servers before Ollama 0.6 do not report capabilities.
  if (!Array.isArray(shown?.capabilities)) return "unknown";
  return shown.capabilities.includes("vision") ? "supported" : "unsupported";
}

async function ollamaModelInfo(config: ProviderConfig, model: string, signal?: AbortSignal): Promise<ModelInfo> {
  const [shown, running] = await Promise.all([
    showOllamaModel(config, model, signal),
    askServer(config, `${ollamaRoot(config)}/api/ps`, undefined, signal),
  ]);
  // Ollama cuts longer requests off without an error, at the size it loaded the
  // model with. The size the model was trained for says nothing about that.
  const loaded = listed(running?.models).find((entry) => entry.model === model || entry.name === model || entry.name === `${model}:latest`);
  const configured = /^num_ctx\s+(\d+)$/m.exec(typeof shown?.parameters === "string" ? shown.parameters : "")?.[1];
  return {
    ...UNKNOWN_MODEL,
    image_input: ollamaImageInput(shown),
    context_window: tokenCount(loaded?.context_length) || tokenCount(Number(configured)),
  };
}

/** llama.cpp, vLLM and several gateways name the size in their model list. */
async function serverContextWindow(config: ProviderConfig, modelId: string, signal?: AbortSignal): Promise<number> {
  if (!config.base_url) return 0;
  const answer = await askServer(config, `${config.base_url.replace(/\/$/, "")}/models`, undefined, signal);
  const entry = listed(answer?.data).find((model) => model.id === modelId);
  const meta = entry?.meta as Record<string, unknown> | null | undefined;
  return tokenCount(meta?.n_ctx) || tokenCount(entry?.max_model_len) || tokenCount(entry?.context_length) || tokenCount(entry?.context_window);
}

function listed(value: unknown): Record<string, unknown>[] {
  return Array.isArray(value) ? value.filter((entry) => typeof entry === "object" && entry !== null) : [];
}

function tokenCount(value: unknown): number {
  return Number.isSafeInteger(value) && (value as number) > 0 ? value as number : 0;
}

/** Ask a model server something it may not know. Never fails. */
async function askServer(config: ProviderConfig, url: string, body: unknown, signal?: AbortSignal): Promise<Record<string, unknown> | undefined> {
  const headers = new Headers({ "content-type": "application/json" });
  if (config.api_key) headers.set("authorization", `Bearer ${config.api_key}`);
  const timeout = AbortSignal.timeout(5_000);
  try {
    const response = await fetch(url, { ...(body === undefined ? {} : { method: "POST", body: JSON.stringify(body) }), headers, redirect: "error", signal: signal ? AbortSignal.any([signal, timeout]) : timeout });
    return response.ok ? await response.json() as Record<string, unknown> ?? undefined : undefined;
  } catch {
    return undefined;
  }
}

function ollamaRoot(config: ProviderConfig): string {
  return (config.base_url ?? "http://127.0.0.1:11434").replace(/\/v1\/?$/, "").replace(/\/$/, "");
}
