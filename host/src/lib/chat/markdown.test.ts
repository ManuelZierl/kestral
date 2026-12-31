import { describe, expect, it } from "vitest";
import { markdownPlainText, renderMarkdown } from "./markdown";

describe("renderMarkdown formatting", () => {
  it("nests indented list items", () => {
    expect(renderMarkdown("1. one\n    - inner\n    - second\n2. two")).toBe(
      "<ol><li>one<ul><li>inner</li><li>second</li></ul></li><li>two</li></ol>",
    );
  });

  it("keeps the nesting when blank lines separate the items", () => {
    expect(renderMarkdown("1. one\n\n    - inner\n\n    - second\n\n2. two")).toBe(
      '<ol><li>one<ul><li>inner</li><li>second</li></ul></li></ol><ol start="2"><li>two</li></ol>',
    );
  });

  it("turns an image into a link without a stray exclamation mark", () => {
    expect(renderMarkdown("![a cat](https://example.com/cat.png)")).toBe(
      '<p><a href="https://example.com/cat.png" target="_blank" rel="noreferrer noopener">a cat</a></p>',
    );
  });

  it("renders bold and italic", () => {
    expect(renderMarkdown("**bold** and *italic*")).toBe(
      "<p><strong>bold</strong> and <em>italic</em></p>",
    );
  });

  it("renders underscore italics but leaves intra-word underscores alone", () => {
    expect(renderMarkdown("_emph_")).toBe("<p><em>emph</em></p>");
    expect(renderMarkdown("a_b_c")).toBe("<p>a_b_c</p>");
  });

  it("renders headings at their level", () => {
    expect(renderMarkdown("# Title")).toBe("<h1>Title</h1>");
    expect(renderMarkdown("### Small")).toBe("<h3>Small</h3>");
  });

  it("renders unordered and ordered lists", () => {
    expect(renderMarkdown("- one\n- two")).toBe("<ul><li>one</li><li>two</li></ul>");
    expect(renderMarkdown("1. one\n2. two")).toBe("<ol><li>one</li><li>two</li></ol>");
    // A list beginning mid-sequence (e.g. one item split out of a longer list)
    // keeps its real numbering via `start`.
    expect(renderMarkdown("3. three\n4. four")).toBe(
      '<ol start="3"><li>three</li><li>four</li></ol>',
    );
  });

  it("renders the list markers the part-splitter also recognizes", () => {
    // These share one definition with messageParts.ts (listSyntax.ts); the
    // renderer must not drop markers the splitter treats as list items, or a
    // split list renders as stray paragraphs.
    expect(renderMarkdown("+ one\n+ two")).toBe("<ul><li>one</li><li>two</li></ul>");
    expect(renderMarkdown("1) one\n2) two")).toBe("<ol><li>one</li><li>two</li></ol>");
    expect(renderMarkdown("  - indented")).toBe("<ul><li>indented</li></ul>");
  });

  it("preserves spaces and words in normal prose", () => {
    expect(renderMarkdown("go to step 0 then step 1")).toBe(
      "<p>go to step 0 then step 1</p>",
    );
  });

  it("renders inline code without formatting its contents", () => {
    expect(renderMarkdown("use `**not bold**` here")).toBe(
      "<p>use <code>**not bold**</code> here</p>",
    );
  });

  it("renders fenced code blocks verbatim", () => {
    expect(renderMarkdown("```\nlet x = 1;\n```")).toBe(
      '<pre><button type="button" class="copy-code" aria-label="Copy code"></button><code>let x = 1;</code></pre>',
    );
  });

  it("separates paragraphs on blank lines", () => {
    expect(renderMarkdown("one\n\ntwo")).toBe("<p>one</p><p>two</p>");
  });

  it("renders safe links with target and rel", () => {
    expect(renderMarkdown("[docs](https://example.com)")).toBe(
      '<p><a href="https://example.com" target="_blank" rel="noreferrer noopener">docs</a></p>',
    );
  });

  it("renders pipe tables with semantic structure and alignment", () => {
    expect(renderMarkdown(
      "| Name | Score | Note |\n| :--- | ---: | :---: |\n| Ada | **10** | `a|b` |\n| Lin | 9 | clear |",
    )).toBe(
      '<div class="markdown-table"><table><thead><tr>' +
        '<th class="align-left">Name</th><th class="align-right">Score</th>' +
        '<th class="align-center">Note</th></tr></thead><tbody>' +
        '<tr><td class="align-left">Ada</td><td class="align-right"><strong>10</strong></td>' +
        '<td class="align-center"><code>a|b</code></td></tr>' +
        '<tr><td class="align-left">Lin</td><td class="align-right">9</td>' +
        '<td class="align-center">clear</td></tr></tbody></table></div>',
    );
  });

  it("supports escaped pipes and normalizes missing or extra body cells", () => {
    expect(renderMarkdown(
      "Label | Value\n--- | ---\nA \\| B | yes | ignored\nOnly one |",
    )).toBe(
      '<div class="markdown-table"><table><thead><tr><th>Label</th><th>Value</th></tr></thead>' +
        '<tbody><tr><td>A | B</td><td>yes</td></tr>' +
        '<tr><td>Only one</td><td></td></tr></tbody></table></div>',
    );
  });

  it("preserves escaped pipes literally inside table code spans", () => {
    expect(renderMarkdown(
      "Expression | Result\n--- | ---\n`a\\|b` | value",
    )).toContain("<td><code>a\\|b</code></td>");
  });

  it("requires a delimiter row and keeps table text offsets readable", () => {
    expect(renderMarkdown("Name | Value\nnot | a table")).toBe(
      "<p>Name | Value not | a table</p>",
    );
    expect(markdownPlainText("Name | Value\n--- | ---\nAda | 10")).toBe("NameValueAda10");
  });
});

describe("renderMarkdown safety", () => {
  it("escapes raw HTML so it cannot execute", () => {
    const html = renderMarkdown("<script>alert(1)</script>");
    expect(html).not.toContain("<script>");
    expect(html).toContain("&lt;script&gt;");
  });

  it("neutralizes javascript: links, leaving them inert text", () => {
    const html = renderMarkdown("[click](javascript:alert(1))");
    // No anchor is emitted and the scheme never reaches an href — it survives
    // only as escaped, non-clickable text, which cannot execute.
    expect(html).not.toContain("<a ");
    expect(html).not.toContain('href="javascript');
    expect(html).toContain("[click](javascript:alert(1))");
  });

  it("cannot break out of an href attribute", () => {
    const html = renderMarkdown('[x](https://e.com" onmouseover="alert(1))');
    expect(html).not.toContain('onmouseover="alert(1)"');
  });

  it("escapes HTML inside inline code and code blocks", () => {
    expect(renderMarkdown("`<img onerror=x>`")).toContain("&lt;img onerror=x&gt;");
    expect(renderMarkdown("```\n<b>hi</b>\n```")).toContain("&lt;b&gt;hi&lt;/b&gt;");
  });

  it("escapes HTML and unsafe links inside table cells", () => {
    const html = renderMarkdown(
      "Name | Value\n--- | ---\n<script>x</script> | [click](javascript:alert(1))",
    );
    expect(html).not.toContain("<script>");
    expect(html).not.toContain("<a ");
    expect(html).toContain("&lt;script&gt;x&lt;/script&gt;");
  });
});

describe("formulas", () => {
  const inline = (source: string) => `<chat-formula>${source}</chat-formula>`;
  const display = (source: string, open = "") => `<chat-formula data-display${open}>${source}</chat-formula>`;

  it("keeps the source of inline formulas and formats nothing in them", () => {
    expect(renderMarkdown("With $a_1 * b_1$ and \\(x_i < y_i\\) *here*.")).toBe(
      `<p>With ${inline("$a_1 * b_1$")} and ${inline("\\(x_i &lt; y_i\\)")} <em>here</em>.</p>`,
    );
    expect(renderMarkdown("| $x$ | **$y$** |\n|---|---|\n| $n$th | $AB$ |")).toContain(`<td>${inline("$n$")}th</td><td>${inline("$AB$")}</td>`);
    expect(renderMarkdown("So $$x^2$$ and \\[y\\] follow")).toBe(`<p>So ${display("$$x^2$$")} and ${display("\\[y\\]")} follow</p>`);
    expect(renderMarkdown("$5$, $2x$, $2 \\text{ if } x$ and $\\$5$")).toBe(`<p>${inline("$5$")}, ${inline("$2x$")}, ${inline("$2 \\text{ if } x$")} and ${inline("$\\$5$")}</p>`);
  });

  it.each([
    "It costs $5 and $10.",
    "From $5-$10 a month, or US$20 and US$30.",
    "Pay $5/month or 6$ a day.",
    "About $20k in cash and 30$ later",
    "$HOME/$PATH and $ x $",
    "a \\( never closed and $x",
  ])("leaves money and lone signs alone: %s", (text) => {
    expect(renderMarkdown(text)).toBe(`<p>${text}</p>`);
  });

  it("shows an escaped dollar sign and leaves code alone", () => {
    expect(renderMarkdown("Pay \\$5 and \\$6 with `$x$`")).toBe("<p>Pay $5 and $6 with <code>$x$</code></p>");
    expect(renderMarkdown("```tex\n$$\nx\n$$\n```")).not.toContain("chat-formula");
    expect(renderMarkdown("$a `b$ c`")).toBe("<p>$a <code>b$ c</code></p>");
  });

  it("takes a block with several lines, also inside a list", () => {
    const matrix = "\\[\n\\begin{pmatrix}\n1 & 2 \\\\\n- 3 & 4\n\\end{pmatrix}\n\\]";
    expect(renderMarkdown(`Before\n${matrix}\nAfter`)).toBe(`<p>Before</p>${display(matrix.replaceAll("&", "&amp;"))}<p>After</p>`);
    expect(renderMarkdown("\\begin{align}\na &= b\n\\end{align}")).toBe(display("\\begin{align}\na &amp;= b\n\\end{align}"));
    expect(renderMarkdown("1. One\n   $$x$$\n2. Two")).toBe(`<ol><li>One${display("$$x$$")}</li><li>Two</li></ol>`);
    expect(renderMarkdown("$$x$$.")).toBe(display("$$x$$"));
  });

  it("does not format an unfinished block, and gives up at an empty line", () => {
    expect(renderMarkdown("$$\na_1 + b_1")).toBe(display("$$\na_1 + b_1", " data-open"));
    expect(renderMarkdown("$$\n\nNo _formula_")).toBe("<p>$$</p><p>No <em>formula</em></p>");
  });

  it("escapes hostile markup and keeps readable offsets", () => {
    const hostile = "$</chat-formula><img src=x onerror=alert(1)>$";
    expect(renderMarkdown(hostile)).toBe(`<p>${inline("$&lt;/chat-formula&gt;&lt;img src=x onerror=alert(1)&gt;$")}</p>`);
    expect(markdownPlainText(`a ${hostile} b`)).toBe(`a ${hostile} b`);
  });

  it("stays fast with many opening signs", () => {
    const started = performance.now();
    for (const sign of ["\\(", "\\[", "$a ", "$$", "`"]) renderMarkdown(sign.repeat(20_000));
    expect(performance.now() - started).toBeLessThan(3000);
  });
});
