import { fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";
import IdentitySettings from "./IdentitySettings.svelte";
import type { GrantView, Identity } from "$lib/api";
import { apps } from "$lib/stores/apps";
import { grants, grantsLoaded, grantsRevision } from "$lib/stores/grants";
import { identities } from "$lib/stores/identities";
import { currentTab } from "$lib/stores/hostState";
import { permissionTarget } from "$lib/stores/navigation";

const { listConnectorConfigs, createIdentity, deleteIdentity, listIdentities, updateIdentity, listChatThreads, listRoutines, requestAppGrants, listApps, listGrants } = vi.hoisted(() => ({
  requestAppGrants: vi.fn(async () => {}),
  updateIdentity: vi.fn(),
  listChatThreads: vi.fn(),
  listRoutines: vi.fn(),
  listApps: vi.fn(),
  listGrants: vi.fn(),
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
  listApps,
  listGrants,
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
  model_access: "local-only",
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
  grantsLoaded.set(true);
  listApps.mockResolvedValue([agentApp()]);
  listGrants.mockResolvedValue([grant]);
  identities.set([]);
});

describe("IdentitySettings", () => {
  it("creates an identity and isolates grants from other users of the same engine", async () => {
    grants.set([grant, { ...grant, grant_id: "other", holder: "identity-2", condition: "silent" }]);
    render(IdentitySettings);
    await waitFor(() => expect(screen.getByText("Researcher")).toBeTruthy());
    await fireEvent.click(screen.getByText("Permissions (1 active)"));
    expect(screen.getByText("Ask me every time")).toBeTruthy();
    expect(screen.getByText("agent-app/*")).toBeTruthy();
    expect(screen.queryByText("Don’t ask")).toBeNull();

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

  it("says that an identity cannot run once its model connector was deleted", async () => {
    listConnectorConfigs.mockResolvedValue([]);
    render(IdentitySettings);

    expect(await screen.findByText(/model connector llm:research was deleted/)).toBeTruthy();
    expect(screen.queryByText("Cannot run: permission missing.")).toBeNull();
  });

  it("deletes an identity through the host contract", async () => {
    vi.stubGlobal("confirm", () => true);
    render(IdentitySettings);
    await waitFor(() => screen.getByText("Researcher"));
    await fireEvent.click(screen.getByRole("button", { name: "Delete identity Researcher" }));
    await waitFor(() => expect(deleteIdentity).toHaveBeenCalledWith("identity-1"));
  });

  it("shows the zone the host derived, whatever the identity is called", async () => {
    listIdentities.mockResolvedValue([
      { ...identity, display_name: "Finance Local", model_access: "cloud-enabled", zone: "cloud" },
      { ...identity, id: "identity-2", display_name: "Revoked", model_access: "none" },
    ]);
    render(IdentitySettings);
    const finance = (await screen.findByText("Finance Local")).closest("article")!;
    expect(within(finance).getByText("Cloud-enabled")).toBeTruthy();
    expect(within(finance).queryByText("Local-only")).toBeNull();
    expect(within(finance).getByText(/can be sent to a cloud provider/)).toBeTruthy();
    expect(within(screen.getByText("Revoked").closest("article")!).getByText("No model access")).toBeTruthy();
  });

  it("reads the zone again when permissions change", async () => {
    render(IdentitySettings);
    await screen.findByText("Local-only");
    listIdentities.mockResolvedValue([{ ...identity, model_access: "cloud-enabled" }]);
    grantsRevision.update((revision) => revision + 1);
    await screen.findByText("Cloud-enabled");
    expect(screen.getByText(/moved between local and cloud/)).toBeTruthy();
  });

  it("says where a connector sends requests before an identity is created", async () => {
    listIdentities.mockResolvedValue([]);
    listConnectorConfigs.mockResolvedValue([{
      id: "llm:remote",
      kind: "open-ai-compatible",
      base_url: "https://models.example.com/v1",
      default_model: "remote",
      default_variant: null,
      default_text_verbosity: null,
      secret_refs: {},
    }]);
    render(IdentitySettings);
    await screen.findByRole("option", { name: /llm:remote/ });
    expect(screen.queryByText("Cloud-enabled")).toBeNull();
    await fireEvent.change(screen.getByLabelText("Model connector"), { target: { value: "llm:remote" } });
    expect(screen.getByText("Cloud-enabled")).toBeTruthy();
  });

  it("lists who may ask an identity and opens its permissions", async () => {
    grants.set([grant, {
      ...grant,
      grant_id: "ask",
      holder: "identity-2",
      holder_display_name: "General Cloud",
      scope: { kind: "exact-capability", provider: "identity-1", capability: "identity.ask" },
    }]);
    render(IdentitySettings);
    await screen.findByText("Who may ask this identity");
    expect(screen.getByText("General Cloud")).toBeTruthy();
    await fireEvent.click(screen.getByRole("button", { name: "Manage permissions for Researcher" }));
    let target: unknown;
    permissionTarget.subscribe((value) => (target = value))();
    expect(target).toMatchObject({ kind: "app", appId: "identity-1" });
    let tab: unknown;
    currentTab.subscribe((value) => (tab = value))();
    expect(tab).toBe("settings");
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
    await fireEvent.click(screen.getByRole("button", { name: "Delete identity Researcher" }));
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
