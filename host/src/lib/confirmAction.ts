// The desktop webview replaces `window.confirm` with a function that returns a
// promise and never asks, so a plain `confirm()` would always count as yes.
import { confirm } from "@tauri-apps/plugin-dialog";

/** Ask before an action that is hard to undo. Closing the question means no. */
export async function confirmAction(question: string): Promise<boolean> {
  if ("__TAURI_INTERNALS__" in window) return confirm(question, { title: "Kestral", kind: "warning" });
  return window.confirm(question);
}
