import { expect, type Page } from "@playwright/test";

/** Regions that scroll sideways on purpose: code, data tables and wide formulas. */
export const SIDEWAYS = "pre, .table-wrap, .markdown-table, chat-formula";

/**
 * Read layout defects from the rendered page, so failures name the element.
 * This runs inside the page, also on the phones of `qualify-mobile.yml`, so it
 * must not use anything from this module.
 */
export function findLayoutProblems(sideways: string): string[] {
  const problems: string[] = [];
  const name = (element: Element) => {
    const label = element.getAttribute("aria-label") ?? element.textContent?.trim().slice(0, 40) ?? "";
    return `<${element.tagName.toLowerCase()} class="${element.getAttribute("class") ?? ""}"> ${label}`;
  };
  // Text kept only for assistive technology sits in a clipped 1px box.
  const screenReaderOnly = (element: Element) => {
    for (let node: Element | null = element; node; node = node.parentElement) {
      if (node.clientWidth <= 1 && node.clientHeight <= 1 && getComputedStyle(node).overflowX === "hidden") return true;
    }
    return false;
  };
  const visible = (element: Element) => {
    const box = element.getBoundingClientRect();
    return box.width > 1 && box.height > 1 && !screenReaderOnly(element) &&
      element.checkVisibility({ opacityProperty: true, visibilityProperty: true });
  };
  const width = document.documentElement.clientWidth;
  if (document.documentElement.scrollWidth > width) problems.push("the page scrolls sideways");
  for (const element of document.body.querySelectorAll<HTMLElement>("*")) {
    if (!visible(element) || element.closest(sideways)) continue;
    const box = element.getBoundingClientRect();
    if (box.right > width + 1 || box.left < -1) {
      problems.push(`outside the ${width}px viewport (${Math.round(box.left)} to ${Math.round(box.right)}): ${name(element)}`);
    }
    const scrolls = ["auto", "scroll"].includes(getComputedStyle(element).overflowX);
    if (scrolls && element.scrollWidth > element.clientWidth + 1) problems.push(`scrolls sideways: ${name(element)}`);
    if (!element.matches("button, a[href], input, select, textarea, summary, [role=button]")) continue;
    // WCAG 2.5.8 exempts links inside a sentence.
    if (element.matches("p a, li a")) continue;
    const target = element.closest("label")?.getBoundingClientRect() ?? box;
    if (target.width < 24 || target.height < 24) {
      problems.push(`touch target ${Math.round(target.width)}x${Math.round(target.height)}: ${name(element)}`);
    }
  }
  return [...new Set(problems)];
}

async function layoutProblems(page: Page): Promise<string[]> {
  return page.evaluate(findLayoutProblems, SIDEWAYS);
}

export async function expectSoundLayout(page: Page, view: string): Promise<void> {
  expect.soft(await layoutProblems(page), view).toEqual([]);
}

/** Fully inside what the owner can see, and not covered by anything. Runs in the page. */
export function isReachable(element: Element): boolean {
  const box = element.getBoundingClientRect();
  const seen = window.visualViewport!;
  // Not `offsetTop`: Safari scrolls the page up to the field above its keyboard.
  const seenFrom = seen.pageTop - window.scrollY;
  const top = document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2);
  return box.top >= seenFrom && box.bottom <= seenFrom + seen.height &&
    box.left >= 0 && box.right <= seen.width && (top === element || element.contains(top));
}

export async function expectReachable(page: Page, label: string): Promise<void> {
  const reachable = () => page.getByLabel(label).evaluate(isReachable);
  await expect.poll(reachable, { message: `${label} is visible and uncovered` }).toBe(true);
}
