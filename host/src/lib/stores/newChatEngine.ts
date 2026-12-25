import { workspaceKey } from "./workspace";

const KEY = "kernel.new-chat-agent-engine";

/** The agent engine the person chose for new chats. Null means Plain LLM. */
export function newChatEngine(): string | null {
  if (typeof localStorage === "undefined") return null;
  return localStorage.getItem(workspaceKey(KEY));
}

export function setNewChatEngine(appId: string | null): void {
  if (typeof localStorage === "undefined") return;
  if (appId === null) localStorage.removeItem(workspaceKey(KEY));
  else localStorage.setItem(workspaceKey(KEY), appId);
}
