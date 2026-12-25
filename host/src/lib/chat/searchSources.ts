import type { Artifact, ChatMessageView } from "$lib/api";

interface Source {
  id: string;
  title: string;
  url: string;
  excerpt: string;
  author: string;
  retrieved_at: string;
  provider: string;
}

// Search results and pages read from them share the `web-sources` shape.
const SOURCE_CAPABILITIES = ["web.search", "web.fetch"];

// Only evidence attached by the host to this turn can resolve a marker.
// The provider supplies the excerpt; the host does not certify its accuracy.
export function searchSources(message: ChatMessageView, artifacts: Artifact[]): Source[] {
  if (message.role !== "assistant" || !message.artifact_ids.length) return [];
  const attached = new Set(message.artifact_ids);
  const sources = new Map<string, Source | null>();
  for (const artifact of artifacts) {
    if (!attached.has(artifact.artifact_id) || artifact.artifact_type !== "web-sources") continue;
    const { capability, produced_by } = artifact.provenance;
    if (!SOURCE_CAPABILITIES.includes(capability.capability) || capability.provider !== produced_by) continue;
    const content = artifact.content;
    if (!content || typeof content !== "object" || Array.isArray(content) ||
        !Array.isArray(content.sources) || content.sources.length > 5) continue;
    for (const value of content.sources) {
      if (!value || typeof value !== "object" || Array.isArray(value)) continue;
      const { id, title, url, excerpt, author, retrieved_at } = value;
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
        sources.set(id, { id, title, url, excerpt, author, retrieved_at, provider: produced_by });
      } else if (prior && (prior.url !== url || prior.excerpt !== excerpt || prior.provider !== produced_by)) {
        sources.set(id, null);
      }
    }
  }
  return [...sources.values()].filter((item): item is Source => item !== null);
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
  if (!sources.length || !html.includes("[src:") || typeof document === "undefined") return html;
  const byId = new Map(sources.map((source) => [source.id, source]));
  const template = document.createElement("template");
  template.innerHTML = html;
  const walker = document.createTreeWalker(template.content, NodeFilter.SHOW_TEXT);
  const nodes: Text[] = [];
  while (walker.nextNode()) nodes.push(walker.currentNode as Text);
  for (const node of nodes) {
    if (node.parentElement?.closest("a, pre, code")) continue;
    let offset = 0;
    const fragment = document.createDocumentFragment();
    for (const match of node.data.matchAll(/\[src:([0-9a-f]{16})\]/g)) {
      const source = byId.get(match[1]);
      if (!source) continue;
      const link = document.createElement("a");
      link.href = source.url;
      link.rel = "noreferrer noopener";
      link.target = "_blank";
      link.title = source.title;
      link.textContent = match[0];
      fragment.append(node.data.slice(offset, match.index), link);
      offset = match.index + match[0].length;
    }
    if (offset) node.replaceWith(fragment, node.data.slice(offset));
  }
  return template.innerHTML;
}
