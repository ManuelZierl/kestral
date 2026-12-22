import { fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";
import IdentitySettings from "./IdentitySettings.svelte";
import type { GrantView, Identity } from "$lib/api";
import { apps } from "$lib/stores/apps";
import { grants, grantsLoaded, grantsRevision } from "$lib/stores/grants";
import { identities } from "$lib/stores/identities";
import { currentTab } from "$lib/stores/hostState";
import { permissionTarget } from "$lib/stores/navigation";

const { listConnectorConfigs, createIdentity, deleteIdentity, listIdentities, listApps, listGrants } = vi.hoisted(() => ({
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
  listApps,
  listGrants,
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
    expect(screen.getByText(/requires-approval/)).toBeTruthy();
    expect(screen.getByText("agent-app/*")).toBeTruthy();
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
});
