import { fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("$lib/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("$lib/api")>();
  return {
    ...actual,
    listGrants: vi.fn(async () => []),
    issueEditorGrant: vi.fn(async () => undefined),
    replaceGrant: vi.fn(async () => undefined),
    requestManifestGrant: vi.fn(async () => undefined),
    revokeGrant: vi.fn(async () => undefined),
    listPackagePermissionRequests: vi.fn(async () => []),
    requestPackagePermission: vi.fn(async () => undefined),
    getAppDataEntry: vi.fn(async () => ({ state: "missing" as const })),
  };
});

import GrantPolicyEditor from "./GrantPolicyEditor.svelte";
import * as api from "$lib/api";
import type { GrantView, InstalledApp } from "$lib/api";
import { apps, appsLoaded } from "$lib/stores/apps";
import { grants, grantsLoaded } from "$lib/stores/grants";
import { artifacts, artifactsLoaded } from "$lib/stores/artifacts";
import { permissionTarget } from "$lib/stores/navigation";

const notes: InstalledApp = {
  manifest: {
    app_id: "notes",
    version: "1",
    display_name: "Notes",
    description: "",
    capabilities: [{ name: "create", description: "", input_schema: {}, effect: "local-write" }],
    surfaces: [], agents: [], skills: [], assistant_profiles: [], automations: [], connectors: [], config_declarations: [], artifact_types: [], extension_points: [], extension_contributions: [], event_subscriptions: [],
    grant_requests: [{ scope: { kind: "exact-capability" as const, provider: "notes", capability: "create" }, data_scope: { kind: "none" as const }, condition: "silent" as const, reason: "Create notes", duration: { kind: "non-expiring" as const } }],
  },
  content_hash: "hash",
  installed_at: "2026-07-10T00:00:00Z",
};

const mcpCalendar: InstalledApp = {
  manifest: {
    app_id: "mcp-calendar",
    version: "1",
    display_name: "Calendar MCP",
    description: "",
    capabilities: [{ name: "create_event", description: "", input_schema: {}, effect: "external-write" }],
    surfaces: [], agents: [], skills: [], assistant_profiles: [], automations: [], connectors: [], config_declarations: [], artifact_types: [], extension_points: [], extension_contributions: [], event_subscriptions: [],
    grant_requests: [],
  },
  content_hash: "mcp-hash",
  installed_at: "2026-07-10T00:00:00Z",
};

const artifactBrowser: InstalledApp = {
  manifest: {
    app_id: "com.ma-zierl.kestral-artifacts",
    version: "1",
    display_name: "Artifacts",
    description: "",
    capabilities: [
      { name: "artifacts.query", description: "", input_schema: {}, effect: "read-only" },
      { name: "artifacts.read", description: "", input_schema: {}, effect: "read-only" },
    ],
    surfaces: [], agents: [], skills: [], assistant_profiles: [], automations: [], connectors: [], config_declarations: [], artifact_types: [], extension_points: [], extension_contributions: [], event_subscriptions: [],
    grant_requests: [],
  },
  content_hash: "artifact-hash",
  installed_at: "2026-07-10T00:00:00Z",
};

function fact(overrides: Partial<GrantView>): GrantView {
  return {
    grant_id: "grant-1", holder: "notes", holder_display_name: "Notes",
    scope: { kind: "exact-capability", provider: "notes", capability: "create" },
    data_scope: { kind: "none" },
    condition: "silent", issued_at: "2026-07-10T00:00:00Z", expires_at: null,
    status: "active", origin: "manifest-requested",
    ...overrides,
  };
}

describe("GrantPolicyEditor", () => {
  beforeEach(() => {
    apps.set([notes]);
    appsLoaded.set(true);
    grants.set([]);
    grantsLoaded.set(true);
    permissionTarget.set(null);
    vi.clearAllMocks();
  });

  it("shows one row per scope even when revoked and re-granted facts coexist", () => {
    grants.set([
      fact({ grant_id: "grant-old", status: "revoked", issued_at: "2026-07-09T00:00:00Z" }),
      fact({ grant_id: "grant-new", issued_at: "2026-07-10T00:00:00Z" }),
    ]);
    render(GrantPolicyEditor);

    const group = within(screen.getByRole("group", { name: "Permissions held by Notes" }));
    expect(group.getAllByText("Notes: Create")).toHaveLength(1);
    expect(group.getByText("Don’t ask")).toBeTruthy();
    expect(group.getByText("1 earlier audit record")).toBeTruthy();
    expect(group.getByText("1 active")).toBeTruthy();
  });

  it("edits exact LLM resource scopes without widening them", async () => {
    const llm = { ...notes, manifest: { ...notes.manifest, app_id: "llm-provider", display_name: "LLM Provider" } };
    apps.set([notes, llm]);
    grants.set([fact({
      holder: "notes",
      scope: { kind: "exact-capability", provider: "llm-provider", capability: "llm.generate" },
      data_scope: { kind: "resources", resource_ids: ["llm-zone:local", "llm-profile:llm-provider/local"] },
    })]);
    render(GrantPolicyEditor);

    await fireEvent.click(screen.getByRole("button", { name: /Edit LLM Provider: Send a request to a model/ }));
    const editor = screen.getByRole("form", { name: /Edit LLM Provider: Send a request to a model/ });
    for (const name of [/llm-zone:local/, /llm-profile:llm-provider\/local/, /llm-zone:cloud/]) {
      await fireEvent.click(within(editor).getByRole("checkbox", { name }));
    }
    await fireEvent.click(within(editor).getByRole("button", { name: "Apply change" }));

    await waitFor(() => expect(api.replaceGrant).toHaveBeenCalledWith(
      "grant-1",
      expect.objectContaining({
        data_scope: { kind: "resources", resource_ids: ["llm-zone:cloud"] },
      }),
    ));
  });

  it("quotes the one stored entry a permission covers", async () => {
    const id = "app-data:notes:pages:record:5f0c3a52";
    vi.mocked(api.getAppDataEntry).mockResolvedValueOnce({
      state: "found",
      fields: [{ name: "title", value: "Shopping", truncated: false }],
      omitted: 0,
      content_bytes: null,
    });
    grants.set([fact({ data_scope: { kind: "resources", resource_ids: [id] } })]);
    render(GrantPolicyEditor);

    expect(await screen.findByText("Shopping")).toBeTruthy();
    expect(screen.getAllByText(/One entry in pages saved by Notes/).length).toBeGreaterThan(0);
    expect(api.getAppDataEntry).toHaveBeenCalledExactlyOnceWith(id);
  });

  it("scrolls to, focuses, and briefly highlights a targeted permission", async () => {
    grants.set([fact({ grant_id: "grant-target", condition: "notify" })]);
    permissionTarget.set({ request: 1, kind: "grant", grantId: "grant-target" });
    render(GrantPolicyEditor);

    const row = screen.getByRole("button", { name: "Edit Notes: Create for Notes" }).closest("li");
    expect(row).toBeTruthy();
    await waitFor(() => {
      expect(row?.classList.contains("highlighted")).toBe(true);
      expect(document.activeElement).toBe(row);
    });
  });

  it("scrolls to, focuses, and briefly highlights a targeted app group", async () => {
    grants.set([fact({ grant_id: "grant-target" })]);
    permissionTarget.set({ request: 2, kind: "app", appId: "notes" });
    render(GrantPolicyEditor);

    const group = screen.getByRole("group", { name: "Permissions held by Notes" });
    await waitFor(() => {
      expect(group.classList.contains("highlighted")).toBe(true);
      expect(document.activeElement).toBe(group);
    });
  });

  it("edits an active permission in place through the replacement command", async () => {
    grants.set([fact({})]);
    render(GrantPolicyEditor);

    await fireEvent.click(screen.getByRole("button", { name: "Edit Notes: Create for Notes" }));
    const editor = screen.getByRole("form", { name: "Edit Notes: Create" });
    await fireEvent.change(within(editor).getByLabelText("Approval"), { target: { value: "notify" } });
    await fireEvent.click(within(editor).getByRole("button", { name: "Apply change" }));

    expect(api.replaceGrant).toHaveBeenCalledWith("grant-1", expect.objectContaining({
      holder: "notes",
      scope: { kind: "exact-capability", provider: "notes", capability: "create" },
      condition: "notify",
      duration: { kind: "non-expiring" },
    }));
  });

  it("revokes the active grant from its row after an inline confirm", async () => {
    grants.set([fact({})]);
    render(GrantPolicyEditor);

    await fireEvent.click(screen.getByRole("button", { name: "Revoke Notes: Create for Notes" }));
    expect(api.revokeGrant).not.toHaveBeenCalled();

    await fireEvent.click(screen.getByRole("button", { name: "Revoke" }));

    expect(api.revokeGrant).toHaveBeenCalledWith("grant-1");
  });

  it("includes file resource scope in permission action names", () => {
    grants.set([fact({ data_scope: { kind: "resources", resource_ids: ["workspace"] } })]);
    render(GrantPolicyEditor);

    expect(screen.getByRole("button", {
      name: "Edit Notes: Create for Resources: workspace for Notes",
    })).toBeTruthy();
  });

  it("keeps the grant when the inline revoke confirm is dismissed", async () => {
    grants.set([fact({})]);
    render(GrantPolicyEditor);

    await fireEvent.click(screen.getByRole("button", { name: "Revoke Notes: Create for Notes" }));
    await fireEvent.click(screen.getByRole("button", { name: "Keep" }));

    expect(api.revokeGrant).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Revoke Notes: Create for Notes" })).toBeTruthy();
  });

  it("re-grants a revoked manifest-declared permission in one click", async () => {
    grants.set([fact({ status: "revoked" })]);
    render(GrantPolicyEditor);

    await fireEvent.click(screen.getByRole("button", { name: "Grant Notes: Create for Notes again" }));

    expect(api.requestManifestGrant).toHaveBeenCalledWith("notes", notes.manifest.grant_requests[0]);
  });

  it("offers never-granted manifest requests with a one-click grant", async () => {
    render(GrantPolicyEditor);

    expect(screen.getByText("Requested, not granted")).toBeTruthy();
    await fireEvent.click(screen.getByRole("button", { name: "Grant Notes: Create for Notes" }));

    expect(api.requestManifestGrant).toHaveBeenCalledWith("notes", notes.manifest.grant_requests[0]);
  });

  it("issues a custom exact-capability grant with optional reason and expiry", async () => {
    render(GrantPolicyEditor);

    await fireEvent.click(screen.getByRole("button", { name: "Add permission" }));

    expect(api.issueEditorGrant).toHaveBeenCalledWith(expect.objectContaining({
      holder: "notes",
      scope: { kind: "exact-capability", provider: "notes", capability: "create" },
      allow_all_provider_scope: false,
      duration: { kind: "non-expiring" },
      reason: "",
    }));
  });

  it("replaces the exact capability control with provider-wide scope when advanced is selected", async () => {
    render(GrantPolicyEditor);

    await fireEvent.click(screen.getByRole("checkbox", { name: /Advanced: every action of this app/ }));

    expect(screen.queryByLabelText("Action")).toBeNull();
    expect(screen.getByText("All current and future actions")).toBeTruthy();
    await fireEvent.click(screen.getByRole("button", { name: "Add permission" }));
    expect(api.issueEditorGrant).toHaveBeenCalledWith(expect.objectContaining({
      scope: { kind: "all-provider-capabilities", provider: "notes" },
      allow_all_provider_scope: true,
    }));
  });

  it("requires an explicit warning acknowledgement before relaxing MCP approval", async () => {
    apps.set([notes, mcpCalendar]);
    grants.set([fact({
      scope: {
        kind: "exact-capability",
        provider: "mcp-calendar",
        capability: "create_event",
      },
      condition: "requires-approval",
    })]);
    render(GrantPolicyEditor);

    await fireEvent.click(screen.getByRole("button", {
      name: "Edit Calendar MCP: Create event for Notes",
    }));
    const editor = screen.getByRole("form", { name: "Edit Calendar MCP: Create event" });
    await fireEvent.change(within(editor).getByLabelText("Approval"), {
      target: { value: "silent" },
    });

    const apply = within(editor).getByRole("button", { name: "Apply change" });
    expect((apply as HTMLButtonElement).disabled).toBe(true);
    const warning = within(editor).getByRole("checkbox", { name: /Future Chat and LLM-driven calls/ });
    await fireEvent.click(warning);
    expect((apply as HTMLButtonElement).disabled).toBe(false);
    await fireEvent.click(apply);

    expect(api.replaceGrant).toHaveBeenCalledWith("grant-1", expect.objectContaining({
      condition: "silent",
      acknowledge_less_interactive_mcp: true,
    }));
  });

  it("requires an explicit artifact selection for a custom Artifacts permission", async () => {
    apps.set([notes, artifactBrowser]);
    render(GrantPolicyEditor);

    await fireEvent.change(screen.getByLabelText("App that provides the action"), {
      target: { value: artifactBrowser.manifest.app_id },
    });
    await fireEvent.click(screen.getByRole("button", { name: "Add permission" }));
    expect(screen.getByRole("alert").textContent).toContain("Choose access to all artifacts");
    expect(api.issueEditorGrant).not.toHaveBeenCalled();

    await fireEvent.click(screen.getByRole("checkbox", { name: /All current and future artifacts/ }));
    await fireEvent.click(screen.getByRole("button", { name: "Add permission" }));
    expect(api.issueEditorGrant).toHaveBeenCalledWith(expect.objectContaining({
      scope: {
        kind: "exact-capability",
        provider: artifactBrowser.manifest.app_id,
        capability: "artifacts.query",
      },
      data_scope: { kind: "all-resources" },
    }));
  });

  it("repairs an existing Artifacts permission with no artifact access", async () => {
    apps.set([notes, artifactBrowser]);
    grants.set([fact({
      scope: {
        kind: "all-provider-capabilities",
        provider: artifactBrowser.manifest.app_id,
      },
      data_scope: { kind: "none" },
      condition: "requires-approval",
    })]);
    render(GrantPolicyEditor);

    expect(screen.getByText("No artifact access")).toBeTruthy();
    await fireEvent.click(screen.getByRole("button", {
      name: "Edit Artifacts: all current and future actions for Notes",
    }));
    await fireEvent.click(screen.getByRole("checkbox", { name: /All current and future artifacts/ }));
    await fireEvent.click(screen.getByRole("button", { name: "Apply change" }));

    expect(api.replaceGrant).toHaveBeenCalledWith("grant-1", expect.objectContaining({
      data_scope: { kind: "all-resources" },
    }));
  });
});

describe("GrantPolicyEditor requested and unavailable permissions", () => {
  it("lists what a package asks for on behalf of Chat and grants it", async () => {
    const chat = { ...notes, manifest: { ...notes.manifest, app_id: "chat", display_name: "Chat", grant_requests: [] } };
    apps.set([notes, chat]);
    grants.set([]);
    const entry = { app_id: "notes", holder: "chat", request: notes.manifest.grant_requests[0] };
    vi.mocked(api.listPackagePermissionRequests).mockResolvedValue([entry]);
    permissionTarget.set({ request: 41, kind: "app", appId: "notes" });
    render(GrantPolicyEditor);

    await fireEvent.click(await screen.findByRole("button", { name: "Grant Notes: Create for Chat" }));

    expect(screen.getByText("Asked for by Notes")).toBeTruthy();
    expect(api.requestPackagePermission).toHaveBeenCalledWith(entry);
  });

  it("does not offer to grant an action the app no longer has", () => {
    apps.set([notes]);
    grants.set([fact({
      status: "revoked",
      origin: "user-added",
      scope: { kind: "exact-capability", provider: "notes", capability: "shred" },
    })]);
    render(GrantPolicyEditor);

    expect(screen.queryByRole("button", { name: /again/ })).toBeNull();
    expect(screen.getByText(/no longer has this action/)).toBeTruthy();
  });

  it("offers neither a purged artifact again nor a requested action that is gone", () => {
    const wanted = { ...notes.manifest.grant_requests[0], scope: { kind: "exact-capability" as const, provider: artifactBrowser.manifest.app_id, capability: "artifacts.shred" } };
    apps.set([{ ...notes, manifest: { ...notes.manifest, grant_requests: [wanted] } }, artifactBrowser]);
    artifacts.set([{ artifact_id: "kept", title: "Kept" }, { artifact_id: "purged", title: "Purged", purge: { version: "1" } }] as never);
    artifactsLoaded.set(true);
    const revoked = (id: string) => fact({
      grant_id: `grant-${id}`,
      status: "revoked",
      origin: "user-added",
      scope: { kind: "exact-capability", provider: artifactBrowser.manifest.app_id, capability: "artifacts.read" },
      data_scope: { kind: "resources", resource_ids: [id] },
    });
    grants.set([revoked("kept"), revoked("purged")]);
    render(GrantPolicyEditor);

    expect(screen.getAllByRole("button", { name: /again/ })).toHaveLength(1);
    expect(screen.getByText("The artifact no longer exists or its content was purged.")).toBeTruthy();
    expect(screen.getByText("Artifacts 1 no longer has this action.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /^Grant .* for Notes$/ })).toBeNull();
    expect(screen.getByText("0 active · 2 inactive · 1 requested")).toBeTruthy();
    artifacts.set([]);
    artifactsLoaded.set(false);
  });

  it("says when the app asked about has no permissions", async () => {
    const quiet = { ...notes, manifest: { ...notes.manifest, app_id: "quiet", display_name: "Quiet", grant_requests: [] } };
    apps.set([quiet]);
    grants.set([]);
    permissionTarget.set({ request: 42, kind: "app", appId: "quiet" });
    render(GrantPolicyEditor);

    expect(await screen.findByText("Quiet holds no permissions and is not asking for any.")).toBeTruthy();
  });

  const memory = {
    ...notes,
    manifest: {
      ...notes.manifest,
      app_id: "memory",
      display_name: "Memory",
      capabilities: [{ ...notes.manifest.capabilities[0], name: "memory.query", input_schema: { "x-kestral-memory-v1": true } }],
    },
  };

  it("refuses another app's memory name at the field", async () => {
    apps.set([memory]);
    grants.set([]);
    render(GrantPolicyEditor);

    const field = await screen.findByLabelText(/Memory name/);
    await waitFor(() => expect((field as HTMLInputElement).value).toBe("memory-ns:memory"));
    await fireEvent.input(field, { target: { value: "memory-ns:other" } });
    await fireEvent.click(screen.getByRole("button", { name: "Add permission" }));

    expect(screen.getByText(/is not this app's memory/)).toBeTruthy();
    expect(api.issueEditorGrant).not.toHaveBeenCalled();

    artifacts.set([{ artifact_id: "artifact-1", title: "Tax notes" }] as never);
    await fireEvent.input(field, { target: { value: "memory-ns:memory" } });
    await fireEvent.click(await screen.findByRole("checkbox", { name: /Tax notes/ }));
    await fireEvent.click(screen.getByRole("button", { name: "Add permission" }));
    expect(api.issueEditorGrant).toHaveBeenCalledWith(expect.objectContaining({
      data_scope: { kind: "resources", resource_ids: ["memory-ns:memory", "artifact-1"] },
    }));
    artifacts.set([]);
  });

  it("accepts a shared memory name, the documented way to pass summaries on", async () => {
    apps.set([memory]);
    grants.set([]);
    render(GrantPolicyEditor);

    const field = await screen.findByLabelText(/Memory name/);
    await waitFor(() => expect((field as HTMLInputElement).value).toBe("memory-ns:memory"));
    await fireEvent.input(field, { target: { value: "memory-ns:shared.budget" } });
    await fireEvent.click(screen.getByRole("button", { name: "Add permission" }));
    expect(api.issueEditorGrant).toHaveBeenCalledWith(expect.objectContaining({
      data_scope: { kind: "resources", resource_ids: ["memory-ns:shared.budget"] },
    }));
  });
});
