/** Brings something that appeared because of a click into view. */
export function reveal(node: HTMLElement) {
  node.scrollIntoView?.({ block: "nearest" });
}

/** The same for a form, which is also ready for typing. */
export function revealForm(node: HTMLElement) {
  reveal(node);
  node.querySelector<HTMLElement>("input, select, textarea")?.focus({ preventScroll: true });
}
