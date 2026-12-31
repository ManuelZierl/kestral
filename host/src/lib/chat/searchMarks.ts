/** The name of the highlight for found words. Its look is in `ChatSurface`. */
const NAME = "chat-search";

export function clearSearchMarks(): void {
  globalThis.CSS?.highlights?.delete(NAME);
}

/**
 * Marks these words in a message without changing its elements, and returns the
 * first place. Older browsers show no marks but still find the place.
 */
export function markWords(message: Element, words: string[]): Range | null {
  clearSearchMarks();
  const ranges: Range[] = [];
  const wanted = [...new Set(words.map((word) => word.toLowerCase()))];
  const texts = document.createTreeWalker(message, NodeFilter.SHOW_TEXT);
  for (let node = texts.nextNode(); node; node = texts.nextNode()) {
    const text = node.textContent!;
    const compared = text.toLowerCase();
    // A few letters change their length in lower case; then positions differ.
    if (compared.length !== text.length) continue;
    for (const word of wanted) {
      for (let at = compared.indexOf(word); at >= 0; at = compared.indexOf(word, at + word.length)) {
        const range = document.createRange();
        range.setStart(node, at);
        range.setEnd(node, at + word.length);
        ranges.push(range);
      }
    }
  }
  if (ranges.length > 0 && globalThis.CSS?.highlights) CSS.highlights.set(NAME, new Highlight(...ranges));
  return ranges.toSorted((a, b) => a.compareBoundaryPoints(Range.START_TO_START, b))[0] ?? null;
}
