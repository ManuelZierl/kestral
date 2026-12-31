import katex from "katex";
import { describe, expect, it } from "vitest";
import { copiedText, formulaSource, OPTIONS } from "./formula";

describe("formulas", () => {
  it("removes delimiters and automatic numbers", () => {
    expect(formulaSource("$x$")).toBe("x");
    expect(formulaSource("$\\$5$")).toBe("\\$5");
    expect(formulaSource("\\(a\\)")).toBe("a");
    expect(formulaSource("$$\na\n$$")).toBe("a");
    expect(formulaSource("\\[ a \\]")).toBe("a");
    expect(formulaSource("\\begin{align}\na\n\\end{align}")).toBe("\\begin{align*}\na\n\\end{align*}");
  });

  it("leaves copying to the browser where no formula is selected", () => {
    document.body.innerHTML = "<p>Then <chat-formula>$x^2$</chat-formula> holds.</p><p>No formula</p>";
    const selection = window.getSelection()!;
    selection.selectAllChildren(document.body.children[1]);
    expect(copiedText(selection)).toBeNull();
  });

  it("draws nothing that links, loads or styles", () => {
    for (const source of ["\\href{javascript:alert(1)}{x}", "\\url{https://example.com}", "\\includegraphics{https://example.com/a.png}", "\\htmlStyle{color:red}{x}", "\\htmlClass{a}{x}", "\\htmlId{a}{x}", "\\htmlData{a=b}{x}"]) {
      expect(() => katex.renderToString(source, OPTIONS)).toThrow();
    }
    expect(katex.renderToString("\\text{<img src=x onerror=alert(1)>}", OPTIONS)).not.toContain("<img");
    expect(() => katex.renderToString("\\def\\a{\\a\\a}\\a", OPTIONS)).toThrow();
  });
});
