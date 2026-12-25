import { get } from "svelte/store";
import { expect, it, vi } from "vitest";
import type { InstalledApp } from "$lib/api";
import { bootstrapStartupApps, listApps } from "$lib/api";
import { apps, refreshApps } from "./apps";
import { identities, refreshIdentities } from "./identities";
import { activeChatThreadId, chatDrafts, setChatDraftText } from "./chatThreads";
import { disconnectWorkspace, hostInitialized, initializeHost, startPolling } from "./hostState";
import { workspaceKey } from "./workspace";

const remote = vi.hoisted(() => ({ url: "https://a.example", stop: vi.fn() }));
vi.mock("$lib/hostTransport", () => ({
  isRemoteTransport: () => true,
  remoteUrlDefault: () => remote.url,
  listenHostEvent: async () => remote.stop,
}));
vi.mock("$lib/api", () => ({
  getActiveKestralProfile: async () => ({ profile_id: "same-profile-id" }),
  bootstrapStartupApps: vi.fn(),
  listApps: vi.fn(async () => [{ content_hash: remote.url }]),
  listArtifacts: async () => [],
  listGrants: async () => [],
  ledgerRecords: async () => [],
  getHostConfig: async () => ({}),
  listConnectorConfigs: async () => [],
  listChatThreads: async () => [{ id: "shared-id" }],
  listIdentities: vi.fn(async () => [{ id: "identity.old" }]),
  getChatThread: async () => ({ id: "shared-id", messages: [], contributions: [] }),
}));

it("reboots a different host and discards delayed results and drafts from the old session", async () => {
  await initializeHost();
  expect(get(hostInitialized)).toBe(true);
  startPolling();
  setChatDraftText("shared-id", "private draft");
  const firstKey = workspaceKey("kernel.active-chat-thread");
  let release!: (apps: InstalledApp[]) => void;
  vi.mocked(listApps).mockReturnValueOnce(new Promise((resolve) => { release = resolve; }));
  const delayed = refreshApps();
  await refreshIdentities();
  const delayedIdentities = refreshIdentities();
  disconnectWorkspace();
  expect(get(identities)).toEqual([]);
  expect(get(activeChatThreadId)).toBeNull();
  expect(get(chatDrafts).size).toBe(0);
  expect(get(apps)).toEqual([]);
  remote.url = "https://b.example";
  await initializeHost();
  release([{ content_hash: "old" } as InstalledApp]);
  await delayed;
  await delayedIdentities;
  expect(get(identities)).toEqual([]);
  expect(remote.stop).toHaveBeenCalledTimes(2);
  expect(bootstrapStartupApps).toHaveBeenCalledTimes(2);
  expect(get(hostInitialized)).toBe(true);
  expect(get(apps)[0].content_hash).toBe(remote.url);
  expect(workspaceKey("kernel.active-chat-thread")).not.toBe(firstKey);
  expect(get(chatDrafts).get("shared-id")?.text).toBe("");
  disconnectWorkspace();
});
