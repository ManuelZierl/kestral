import { fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";
import IdentitySettings from "./IdentitySettings.svelte";
import type { GrantView, Identity } from "$lib/api";
import { apps } from "$lib/stores/apps";
import { grants } from "$lib/stores/grants";
import { identities } from "$lib/stores/identities";

const { listConnectorConfigs, createIdentity, deleteIdentity, listIdentities, updateIdentity, listChatThreads, listRoutines, requestAppGrants } = vi.hoisted(() => ({
  requestAppGrants: vi.fn(async () => {}),
  updateIdentity: vi.fn(),
  listChatThreads: vi.fn(),
  listRoutines: vi.fn(),
  listConnectorConfigs: vi.fn(),
  createIdentity: vi.fn(),
  deleteIdentity: vi.fn(),
  listIdentities: vi.fn(),
}));

vi.mock("$lib/api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("$lib/api")>()),
  listConnectorConfigs,
  createIdentity,
  deleteIdentity,
  listIdentities,
  updateIdentity,
  listChatThreads,
  requestAppGrants,
  listApps: vi.fn(async () => [{ manifest: { app_id: "agent-app", display_name: "Agent App", agents: [], capabilities: [{ name: "agent.run" }] } }]),
  listGrants: vi.fn(async () => []),
}));
vi.mock("$lib/routinesApi", async (importOriginal) => ({
  ...(await importOriginal<typeof import("$lib/routinesApi")>()),
  listRoutines,
}));

function agentApp() {
  return { manifest: { app_id: "agent-app", display_name: "Agent App", agents: [], capabilities: [{ name: "agent.run" }] } } as never;
}

const identity: Identity = {
  id: "identity-1",
  display_name: "Researcher",
  agent_app_id: "agent-app",
  profile_id: "llm:research",
  instructions: "Be precise.",
  skills: ["research"],
  zone: "local",
};

const grant = {
  grant_id: "grant-1",
  holder: "identity-1",
  holder_display_name: "Agent App",
  scope: { kind: "all-provider-capabilities", provider: "agent-app" },
  data_scope: { kind: "none" },
  condition: "requires-approval",
  issued_at: "2026-01-01T00:00:00Z",
  expires_at: null,
  status: "active",
  origin: "system-bundled",
} as GrantView;

beforeEach(() => {
  vi.clearAllMocks();
  listIdentities.mockResolvedValue([identity]);
  listConnectorConfigs.mockResolvedValue([{
    id: "llm:research",
    kind: "ollama",
    base_url: "http://localhost:11434",
    default_model: "research",
    default_variant: null,
    default_text_verbosity: null,
    secret_refs: {},
  }]);
  listChatThreads.mockResolvedValue([]);
  listRoutines.mockResolvedValue([]);
  updateIdentity.mockResolvedValue(undefined);
  createIdentity.mockResolvedValue(undefined);
  deleteIdentity.mockResolvedValue(undefined);
  apps.set([agentApp()]);
  grants.set([grant]);
  identities.set([]);
});

describe("IdentitySettings", () => {
  it("creates an identity and isolates grants from other users of the same engine", async () => {
    grants.set([grant, { ...grant, grant_id: "other", holder: "identity-2", condition: "silent" }]);
    render(IdentitySettings);
    await waitFor(() => expect(screen.getByText("Researcher")).toBeTruthy());
    await fireEvent.click(screen.getByText(/Inspect grants/));
    expect(screen.getByText(/requires-approval/)).toBeTruthy();
    expect(screen.queryByText(/silent/)).toBeNull();

    await fireEvent.input(screen.getByLabelText("Display name"), { target: { value: "Writer" } });
    await fireEvent.change(screen.getByLabelText("Agent app"), { target: { value: "agent-app" } });
    await fireEvent.change(screen.getByLabelText("Model connector"), { target: { value: "llm:research" } });
    await fireEvent.click(screen.getByRole("button", { name: "Create identity" }));

    await waitFor(() => expect(createIdentity).toHaveBeenCalledWith({
      display_name: "Writer",
      agent_app_id: "agent-app",
      profile_id: "llm:research",
      instructions: "",
      skills: [],
    }));
  });

  it("deletes an identity through the host contract", async () => {
    vi.stubGlobal("confirm", () => true);
    render(IdentitySettings);
    await waitFor(() => screen.getByText("Researcher"));
    await fireEvent.click(screen.getByRole("button", { name: "Delete identity" }));
    await waitFor(() => expect(deleteIdentity).toHaveBeenCalledWith("identity-1"));
  });

  it("edits an identity and asks before a change that drops its permissions", async () => {
    const confirmed = vi.fn(() => false);
    vi.stubGlobal("confirm", confirmed);
    listConnectorConfigs.mockResolvedValue(["llm:research", "llm:other"].map((id) => ({
      id, kind: "ollama", base_url: "http://localhost:11434", default_model: "research",
      default_variant: null, default_text_verbosity: null, secret_refs: {},
    })));
    render(IdentitySettings);
    await waitFor(() => screen.getByText("Researcher"));
    await fireEvent.click(screen.getByRole("button", { name: "Edit identity Researcher" }));
    await fireEvent.input(screen.getByLabelText("Instructions"), { target: { value: "Be brief." } });
    await fireEvent.click(screen.getByRole("button", { name: "Save changes" }));
    await waitFor(() => expect(updateIdentity).toHaveBeenCalledWith("identity-1", expect.objectContaining({ instructions: "Be brief." })));
    expect(confirmed).not.toHaveBeenCalled();

    await fireEvent.click(await screen.findByRole("button", { name: "Edit identity Researcher" }));
    await fireEvent.change(screen.getByLabelText("Model connector"), { target: { value: "llm:other" } });
    await fireEvent.click(screen.getByRole("button", { name: "Save changes" }));
    expect(confirmed).toHaveBeenCalled();
    expect(updateIdentity).toHaveBeenCalledTimes(1);
  });

  it("names the chats and routines a deletion affects", async () => {
    const confirmed = vi.fn((_message: string) => false);
    vi.stubGlobal("confirm", confirmed);
    listChatThreads.mockResolvedValue([{ id: "t", title: "Budget", identity_id: "identity-1" }, { id: "u", title: "Other" }]);
    listRoutines.mockResolvedValue([{ spec: { name: "Morning", identity_id: "identity-1" } }]);
    render(IdentitySettings);
    await waitFor(() => screen.getByText("Researcher"));
    await fireEvent.click(screen.getByRole("button", { name: "Delete identity" }));
    await waitFor(() => expect(confirmed).toHaveBeenCalled());
    const message = confirmed.mock.calls[0][0];
    expect(message).toContain("can no longer send: Budget.");
    expect(message).toContain("routines will be paused: Morning.");
    expect(message).not.toContain("Other");
    expect(deleteIdentity).not.toHaveBeenCalled();
  });

  it("says why an identity cannot run and reports a blank name", async () => {
    apps.set([agentApp(), { manifest: { app_id: "identity-1", display_name: "Researcher", capabilities: [], grant_requests: [{
      scope: { kind: "exact-capability", provider: "agent-app", capability: "agent.run" },
      data_scope: { kind: "none" }, condition: "silent", reason: "run", duration: { kind: "non-expiring" },
    }] } } as never]);
    grants.set([]);
    render(IdentitySettings);
    expect(await screen.findByText("Cannot run: permission missing.")).toBeTruthy();
    await fireEvent.input(screen.getByLabelText("Display name"), { target: { value: "   " } });
    await fireEvent.click(screen.getByRole("button", { name: "Create identity" }));
    expect(screen.getByText("Enter a name for the identity.")).toBeTruthy();
    expect(createIdentity).not.toHaveBeenCalled();
  });

  it("asks for an identity's missing permissions in one request", async () => {
    apps.set([agentApp(), { manifest: { app_id: "identity-1", display_name: "Researcher", capabilities: [], grant_requests: [{
      scope: { kind: "exact-capability", provider: "agent-app", capability: "agent.run" },
      data_scope: { kind: "none" }, condition: "silent", reason: "run", duration: { kind: "non-expiring" },
    }] } } as never]);
    grants.set([]);
    render(IdentitySettings);
    await fireEvent.click(await screen.findByRole("button", { name: "Grant permission…" }));
    await waitFor(() => expect(requestAppGrants).toHaveBeenCalledWith("identity-1"));
    expect(requestAppGrants).toHaveBeenCalledOnce();
  });
});
