/**
 * Text as it is compared in a search: without case and accents, like the
 * host's message search (`chat_search.rs`).
 */
export function foldText(text: string): string {
  return text.normalize("NFKD").replace(/[\u0300-\u036f]/g, "").toLowerCase().replaceAll("ß", "ss");
}
