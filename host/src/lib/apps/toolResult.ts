import type { JsonValue } from "$lib/api";

export interface ResultLink {
  title: string;
  url: string;
  host: string;
  summary: string;
}

type Readable = { kind: "text"; text: string } | { kind: "links"; links: ResultLink[] } | null;

function record(value: JsonValue): Record<string, JsonValue> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value) ? value : null;
}

function firstString(item: Record<string, JsonValue>, keys: string[]): string {
  for (const key of keys) {
    const value = item[key];
    if (typeof value === "string" && value.trim()) return value;
  }
  return "";
}

// Result URLs are untrusted: only ordinary web addresses become links, and the
// host name is shown beside the title the server chose.
function link(value: JsonValue): ResultLink | null {
  const item = record(value);
  if (!item) return null;
  let url: URL;
  try {
    url = new URL(firstString(item, ["url", "link", "href"]));
  } catch {
    return null;
  }
  if (url.protocol !== "https:" && url.protocol !== "http:") return null;
  return {
    title: firstString(item, ["title", "name"]) || url.href,
    url: url.href,
    host: url.host,
    summary: firstString(item, ["excerpt", "snippet", "summary", "description", "text", "content"]),
  };
}

function linkList(value: JsonValue): ResultLink[] | null {
  if (!Array.isArray(value) || value.length === 0) return null;
  const links = value.map(link);
  return links.every((entry) => entry !== null) ? links : null;
}

/** The part of a tool result a person can read without JSON, if there is one. */
export function readableResult(result: JsonValue): Readable {
  if (typeof result === "string") return { kind: "text", text: result };
  if (Array.isArray(result)) {
    const texts = result.map((item) => {
      const block = record(item);
      return block?.type === "text" && typeof block.text === "string" ? block.text : null;
    });
    if (texts.length > 0 && texts.every((text) => text !== null)) return { kind: "text", text: texts.join("\n\n") };
  }
  const candidates = Array.isArray(result) ? [result] : Object.values(record(result) ?? {});
  for (const candidate of candidates) {
    const links = linkList(candidate);
    if (links) return { kind: "links", links };
  }
  return null;
}
