import { expect, send, test } from "./fixtures";
import { expectSoundLayout } from "./layout";

const shot = process.env.REVIEW_SHOTS;

const reply = [
  "The roots of $ax^2 + bx + c = 0$ are",
  "",
  "$$",
  "x_{1,2} = \\frac{-b \\pm \\sqrt{b^2 - 4ac}}{2a}",
  "$$",
  "",
  "With \\(\\alpha \\in \\mathbb{R}\\) this costs $5 to $10, and `$x$` stays code.",
  "",
  "1. A matrix",
  "   \\[\\begin{pmatrix} 1 & 2 \\\\ 3 & 4 \\end{pmatrix} \\cdot \\vec{v}\\]",
  "2. Several lines",
  "",
  "\\begin{align}",
  "f(x) &= \\int_0^\\infty e^{-x^2}\\,dx \\\\",
  "     &= \\frac{\\sqrt{\\pi}}{2} \\quad \\text{(Größe: positiv)}",
  "\\end{align}",
  "",
  "A wide one: $$a_1 + a_2 + a_3 + a_4 + a_5 + a_6 + a_7 + a_8 + a_9 + a_{10} + a_{11} + a_{12} + a_{13} = \\sum_{i=1}^{13} a_i$$",
  "",
  "Inline and wide: $\\underbrace{a_1 + a_2 + a_3 + a_4 + a_5 + a_6 + a_7 + a_8 + a_9 + a_{10} + a_{11} + a_{12}}_{12}$ ends here.",
  "",
  "| Term | Value |",
  "|---|---|",
  "| $\\sigma^2$ | $\\frac{1}{n}\\sum (x_i - \\bar{x})^2$ |",
  "",
  "Broken: $\\frac{1}{$ and $\\nosuchcommand{x}$.",
  "",
  "$\\href{javascript:alert(1)}{link}$ and $\\text{<img src=x onerror=alert(1)>}$",
].join("\n");

test("formulas are drawn, fit the page and copy as their source", async ({ chat: page, kestral, context }) => {
  kestral.model.replies["Solve it"] = reply;
  const scripts: string[] = [];
  page.on("request", (request) => scripts.push(request.url()));
  page.on("dialog", (dialog) => { throw new Error(dialog.message()); });
  await context.grantPermissions(["clipboard-read", "clipboard-write"]);
  await send(page, "Solve it");
  const answer = page.locator("article.entry.assistant").last();
  const formulas = answer.locator("chat-formula");
  await expect(formulas).toHaveCount(13);
  const drawn = answer.locator("chat-formula .katex");
  await expect(drawn).toHaveCount(10);
  // The wide formulas scroll by themselves; the page does not.
  await expectSoundLayout(page, "formulas");
  // Nothing of a formula is cut off above or below.
  const cut = await formulas.evaluateAll((all) => all.filter((formula) => formula.scrollHeight > formula.clientHeight + 1 && formula.shadowRoot).length);
  expect(cut).toBe(0);
  const box = await formulas.first().evaluate((element) => {
    const text = document.createRange();
    text.selectNode(element.previousSibling!);
    const formula = element.shadowRoot!.querySelector(".katex-base")!.getBoundingClientRect();
    return { words: text.getBoundingClientRect().bottom, formula: formula.bottom };
  });
  expect(Math.abs(box.words - box.formula)).toBeLessThan(5);
  await expect(answer.locator("chat-formula :is(a, img)")).toHaveCount(0);
  // Everything comes from Kestral itself.
  expect(scripts.filter((url) => !url.startsWith(kestral.origin))).toEqual([]);

  // Screen readers get the formula as MathML, without the letters used to draw it.
  await expect(answer.locator("chat-formula math").first()).toBeAttached();
  await expect(answer.locator("chat-formula .katex-html").first()).toHaveAttribute("aria-hidden", "true");

  await answer.locator(".text.markdown").evaluate((text) => window.getSelection()!.selectAllChildren(text));
  await page.keyboard.press("ControlOrMeta+c");
  const copied = await page.evaluate(() => navigator.clipboard.readText());
  expect(copied).toContain("The roots of $ax^2 + bx + c = 0$ are");
  expect(copied).toContain("x_{1,2} = \\frac{-b \\pm \\sqrt{b^2 - 4ac}}{2a}");
  expect(copied).toContain("costs $5 to $10");

  await page.evaluate(() => window.getSelection()!.removeAllRanges());
  if (shot) {
    for (const scheme of ["light", "dark"] as const) {
      await page.emulateMedia({ colorScheme: scheme });
      await answer.screenshot({ path: `${shot}/formulas-${scheme}.png` });
    }
    await page.setViewportSize({ width: 1200, height: 900 });
    await answer.screenshot({ path: `${shot}/formulas-wide.png` });
  }
});

test("a formula shows its source until the reply contains all of it", async ({ chat: page, kestral }) => {
  kestral.model.replies["slow formula"] = "Look:\n\n$$\n\\frac{a_1}{b_1}";
  await send(page, "a slow formula");
  const formula = page.locator("article.entry.assistant").last().locator("chat-formula");
  await expect(formula).toHaveText("$$\n\\frac{a_1}{b_1}");
  await expect(formula.locator(".katex")).toHaveCount(0);
  kestral.model.say("\n$$\n\nDone.");
  await expect(formula.locator(".katex")).toBeVisible();
  kestral.model.finish();
  await expect(page.getByText("Done.", { exact: true })).toBeVisible();
});
