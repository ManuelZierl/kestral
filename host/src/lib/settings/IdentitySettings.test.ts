import { fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";
import IdentitySettings from "./IdentitySettings.svelte";
import type { GrantView, Identity } from "$lib/api";
import { apps } from "$lib/stores/apps";
import { grants } from "$lib/stores/grants";
import { identities } from "$lib/stores/identities";

const { listConnectorConfigs, createIdentity, deleteIdentity, listIdentities } = vi.hoisted(() => ({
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
});
