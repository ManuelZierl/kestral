import type { Artifact, ChatMessageView } from "$lib/api";

export interface Source {
  id: string;
  title: string;
  url: string;
  excerpt: string;
  author: string;
  retrieved_at: string;
  provider: string;
  /** What the model received of the page. A search result has only its excerpt. */
  text?: string;
  /** The page's own date, `YYYY-MM-DD`. */
  published_at?: string;
}

export interface UnreadSource {
  /** An address or a search. */
  what: string;
  reason: string;
}

// Search results and pages read from them share the `web-sources` shape.
const SOURCE_CAPABILITIES = ["web.search", "web.fetch", "web.research"];
const MAX_SOURCES = 16;
const MARKER = /\[src:([0-9a-f]{16})\]/g;

function sourceContents(message: ChatMessageView, artifacts: Artifact[]) {
  if (message.role !== "assistant" || !message.artifact_ids.length) return [];
  const attached = new Set(message.artifact_ids);
  return artifacts.flatMap(({ artifact_id, artifact_type, provenance: { capability, produced_by }, content }) =>
    attached.has(artifact_id) && artifact_type === "web-sources"
      && SOURCE_CAPABILITIES.includes(capability.capability) && capability.provider === produced_by
      && content && typeof content === "object" && !Array.isArray(content)
      ? [{ content, provider: produced_by }] : []);
}

// Only evidence attached by the host to this turn can resolve a marker.
// The provider supplies the excerpt; the host does not certify its accuracy.
export function searchSources(message: ChatMessageView, artifacts: Artifact[]): Source[] {
  const sources = new Map<string, Source | null>();
  for (const { content, provider } of sourceContents(message, artifacts)) {
    if (!Array.isArray(content.sources) || content.sources.length > MAX_SOURCES) continue;
    for (const value of content.sources) {
      if (!value || typeof value !== "object" || Array.isArray(value)) continue;
      const { id, title, url, excerpt, author, retrieved_at, text, published_at } = value;
      if (typeof id !== "string" || !/^[0-9a-f]{16}$/.test(id) ||
          typeof url !== "string" || url.length > 2048 || !url.startsWith("https://") ||
          typeof title !== "string" || !title || title.length > 240 ||
          typeof excerpt !== "string" || excerpt.length > 900 ||
          typeof author !== "string" || author.length > 100 ||
          typeof retrieved_at !== "string" || !Number.isFinite(Date.parse(retrieved_at))) continue;
      if (!URL.canParse(url)) continue;
      const target = new URL(url);
      if (target.username || target.password || target.href !== url) continue;
      const prior = sources.get(id);
      if (prior === undefined) {
        sources.set(id, {
          id, title, url, excerpt, author, retrieved_at, provider,
          ...(typeof text === "string" && text.length <= 50_000 ? { text } : {}),
          ...(typeof published_at === "string" && /^\d{4}-\d\d-\d\d$/.test(published_at) ? { published_at } : {}),
        });
      } else if (prior && (prior.url !== url || prior.excerpt !== excerpt || prior.provider !== provider)) {
        sources.set(id, null);
      }
    }
  }
  // The number of a source is its place here: cited ones first, in reading order.
  const cited = [...message.text.matchAll(MARKER)].map((match) => match[1]);
  const place = ({ id }: Source) => (cited.includes(id) ? cited.indexOf(id) : cited.length);
  return [...sources.values()].filter((item): item is Source => item !== null).sort((a, b) => place(a) - place(b));
}

/** Searches and pages that gave nothing, with the provider's reason. */
export function unreadSources(message: ChatMessageView, artifacts: Artifact[]): UnreadSource[] {
  return sourceContents(message, artifacts).flatMap(({ content }) => {
    const entries = (value: unknown): Record<string, unknown>[] =>
      Array.isArray(value) ? value.slice(0, MAX_SOURCES).filter((item) => item && typeof item === "object") : [];
    return [
      ...entries(content.searches).map(({ query, error, results }) => ({ what: query, reason: results === 0 ? "No results" : error })),
      ...entries(content.unread).map(({ url, reason }) => ({ what: url, reason })),
    ].filter((item): item is UnreadSource => typeof item.what === "string" && typeof item.reason === "string")
      .map(({ what, reason }) => ({ what: what.slice(0, 2048), reason: reason.slice(0, 600) }));
  });
}

export function documentSources(message: ChatMessageView, artifacts: Artifact[]) {
  if (message.role !== "assistant" || !message.artifact_ids.length) return [];
  const attached = new Set(message.artifact_ids);
  return artifacts.flatMap(({ artifact_id, artifact_type, provenance, content }) => {
    if (!attached.has(artifact_id) || artifact_type !== "document-evidence" ||
        provenance.capability.capability !== "memory.query" ||
        provenance.capability.provider !== provenance.produced_by ||
        !content || typeof content !== "object" || Array.isArray(content) ||
        !Array.isArray(content.sources) || content.sources.length > 6) return [];
    return content.sources.flatMap(item => {
      if (!item || typeof item !== "object" || Array.isArray(item)) return [];
      const { resource_id, path, sha256, location, method, offset, excerpt } = item;
      if (typeof resource_id !== "string" || !resource_id || resource_id.length > 512 ||
          typeof path !== "string" || path.length > 1000 ||
          typeof sha256 !== "string" || !/^[a-f0-9]{64}$/.test(sha256) ||
          typeof location !== "string" || !location || location.length > 256 ||
          typeof method !== "string" || !method || method.length > 64 ||
          typeof offset !== "number" || !Number.isSafeInteger(offset) || offset < 0 ||
          typeof excerpt !== "string" || !excerpt || [...excerpt].length > 1200) return [];
      return [{ resource_id, path, sha256, location, method, offset, excerpt, provider: provenance.produced_by }];
    });
  });
}

/** Input is rendered, escaped Markdown, never raw model text. */
export function linkSources(html: string, sources: Source[]): string {
  if (!html.includes("[src:") || typeof document === "undefined") return html;
  const byId = new Map(sources.map((source, index) => [source.id, { ...source, number: index + 1 }]));
  const template = document.createElement("template");
  template.innerHTML = html;
  const walker = document.createTreeWalker(template.content, NodeFilter.SHOW_TEXT);
  const nodes: Text[] = [];
  while (walker.nextNode()) nodes.push(walker.currentNode as Text);
  for (const node of nodes) {
    if (node.parentElement?.closest("a, pre, code, chat-formula")) continue;
    let offset = 0;
    const fragment = document.createDocumentFragment();
    for (const match of node.data.matchAll(MARKER)) {
      const source = byId.get(match[1]);
      const mark = document.createElement(source ? "a" : "span");
      mark.className = source ? "citation" : "citation unmatched";
      mark.title = source?.title ?? "This source is not among those retrieved for this reply.";
      // Selections and marks count the characters of the message, so the text
      // stays and a style shows the label in its place.
      mark.textContent = match[0];
      mark.dataset.label = source ? `[${source.number}]` : "[unmatched source]";
      if (source && mark instanceof HTMLAnchorElement) {
        mark.href = source.url;
        mark.rel = "noreferrer noopener";
        mark.target = "_blank";
        mark.setAttribute("aria-label", `Source ${source.number}: ${source.title}`);
      }
      fragment.append(node.data.slice(offset, match.index), mark);
      offset = match.index + match[0].length;
    }
    if (offset) node.replaceWith(fragment, node.data.slice(offset));
  }
  return template.innerHTML;
}
