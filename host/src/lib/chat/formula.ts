// Shows the LaTeX formulas in a reply. `renderMarkdown` writes a formula as
// <chat-formula>source</chat-formula>. This element draws it in its shadow tree,
// so the text of the message stays the source: copying, text marks and search
// see what the model wrote, and a formula that cannot be drawn stays readable.
//
// SECURITY: KaTeX builds the markup from its own parse tree and escapes text.
// A formula with a link, image, class, style or attribute is not drawn. The limits keep it from growing without bounds.

import type { KatexOptions } from "katex";

const MAX_SOURCE = 10_000;
const KEPT = 300;

export const OPTIONS: KatexOptions = {
  throwOnError: true,
  trust: ({ command }) => {
    throw new Error(`${command} is not allowed`);
  },
  // Concerns style, such as an umlaut outside \text, and not safety.
  strict: "ignore",
  maxExpand: 500,
  maxSize: 20,
};

// Scrolling sideways also cuts off what stands out above and below, such as a
// small index. The padding leaves room for it.
const SHELL = `
  :host { display: inline-flex; max-width: 100%; overflow: auto hidden; padding-block: 0.35em; margin-block: -0.35em; }
  :host([data-display]) { display: block; margin: 0 0 0.7rem; padding: 0.35em 0; }
  .katex { font-size: 1.12em; }
  .katex-display { margin: 0; }
  /* Centered, but the start of a wide formula stays reachable. */
  .katex-display > .katex { width: max-content; min-width: 100%; }
`;

type Draw = (source: string, display: boolean) => string | null;
let draw: Draw | undefined;
let styles: CSSStyleSheet[] = [];
let loading: Promise<void> | undefined;

/** Most replies contain no formula, so KaTeX is loaded with the first one. */
function load(): Promise<void> {
  loading ??= Promise.all([
    import("katex"),
    import("katex/dist/katex.min.css?inline"),
    // Fonts have to be declared in the document, not in a shadow tree.
    import("katex/dist/katex.min.css"),
  ]).then(([{ default: katex }, { default: css }]) => {
    styles = [css.replace(/@font-face\{[^}]*\}/g, ""), SHELL].map((text) => {
      const sheet = new CSSStyleSheet();
      sheet.replaceSync(text);
      return sheet;
    });
    // A reply that is being written is drawn again with every new piece.
    const drawn = new Map<string, string | null>();
    draw = (source, display) => {
      const key = `${display} ${source}`;
      let html = drawn.get(key);
      if (html === undefined) {
        try {
          html = katex.renderToString(source, { ...OPTIONS, displayMode: display });
        } catch {
          html = null;
        }
        if (drawn.size >= KEPT) drawn.delete(drawn.keys().next().value!);
        drawn.set(key, html);
      }
      return html;
    };
  });
  return loading;
}

/** What KaTeX gets: without delimiters, and without equation numbers, which
 * would count through every formula on the page. */
export function formulaSource(text: string): string {
  return text
    .trim()
    .replace(/^(\$\$|\\\[|\\\()([^]*)(\$\$|\\\]|\\\))$/, "$2")
    .replace(/^\$([^]*)\$$/, "$1")
    .replace(/\\(begin|end)\{(equation|align|gather)\}/g, "\\$1{$2*}")
    .trim();
}

class ChatFormula extends HTMLElement {
  connectedCallback(): void {
    const text = this.textContent ?? "";
    // The rest of an open formula has not arrived yet.
    if (this.hasAttribute("data-open") || text.length > MAX_SOURCE) return;
    if (draw) this.show(text);
    else void load().then(() => this.isConnected && this.show(text), () => {});
  }

  private show(text: string): void {
    const html = draw?.(formulaSource(text), this.hasAttribute("data-display"));
    if (!html) return;
    const root = this.shadowRoot ?? this.attachShadow({ mode: "open" });
    root.adoptedStyleSheets = styles;
    root.innerHTML = html;
  }
}

if (typeof customElements !== "undefined" && !customElements.get("chat-formula")) {
  customElements.define("chat-formula", ChatFormula);
}

/** The text a selection copies. A browser would copy what a formula is drawn
 * with, so the source takes its place. Null leaves the browser to it. */
export function copiedText(selection: Selection | null): string | null {
  if (!selection || selection.isCollapsed || selection.rangeCount === 0) return null;
  const range = selection.getRangeAt(0);
  const content = document.createElement("div");
  content.append(range.cloneContents());
  const formulas = content.querySelectorAll("chat-formula");
  if (formulas.length === 0) return null;
  for (const formula of formulas) formula.replaceWith(formula.textContent ?? "");
  // Line breaks between paragraphs exist only in a page.
  content.style.cssText = "position: fixed; opacity: 0; pointer-events: none; white-space: pre-line;";
  document.body.append(content);
  const text = content.innerText;
  content.remove();
  return text;
}
