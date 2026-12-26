import { fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { beforeEach, expect, it, vi } from "vitest";

vi.mock("$lib/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("$lib/api")>();
  return {
    ...actual,
    listTrustedFileResources: vi.fn(async () => []),
    registerFileResource: vi.fn(async () => undefined),
    removeFileResource: vi.fn(async () => undefined),
    grantFileResourceAccess: vi.fn(async () => undefined),
    revokeGrant: vi.fn(async () => undefined),
    listGrants: vi.fn(async () => []),
    setFileResourceWatch: vi.fn(async () => undefined),
  };
});

vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

import FileResourcesSettings from "./FileResourcesSettings.svelte";
import * as api from "$lib/api";
import type { TrustedFileResourceView } from "$lib/api";
import { apps } from "$lib/stores/apps";
import { grants } from "$lib/stores/grants";
import { fileResources, fileResourcesLoaded, refreshFileResources } from "$lib/stores/fileResources";

beforeEach(() => {
  sessionStorage.clear();
  fileResources.set([]);
  fileResourcesLoaded.set(true);
  vi.clearAllMocks();
  vi.mocked(api.listTrustedFileResources).mockReset().mockResolvedValue([]);
  vi.mocked(api.registerFileResource).mockReset().mockResolvedValue({
    resource_id: "registered-resource",
    display_name: "Registered resource",
    canonical_path: "/registered-resource",
    kind: "directory",
    created_at: "2026-08-03T00:00:00Z",
    status: "active",
    watch_enabled: false,
  } satisfies TrustedFileResourceView);
  vi.mocked(api.removeFileResource).mockReset().mockResolvedValue(undefined);
  vi.mocked(api.grantFileResourceAccess).mockReset().mockResolvedValue(undefined);
  vi.mocked(api.setFileResourceWatch).mockReset().mockResolvedValue({
    resource_id: "resource-1",
    display_name: "Documents",
    canonical_path: "/documents",
    kind: "directory",
    created_at: "2026-07-20T12:00:00Z",
    status: "active",
    watch_enabled: true,
  });
});

it("registers a server-side path in browser host mode", async () => {
  sessionStorage.setItem("host.remote.url", "http://localhost:1420");
  render(FileResourcesSettings);

  const input = screen.getByLabelText("File or folder path on the Kestral host");
  await fireEvent.input(input, { target: { value: "/srv/kestral/documents" } });
  await fireEvent.click(screen.getByRole("button", { name: "Register host path" }));

  await waitFor(() => expect(api.registerFileResource).toHaveBeenCalledWith(
    "/srv/kestral/documents",
  ));
});

it("renders the file resources settings shell", async () => {
  render(FileResourcesSettings);
  await refreshFileResources();

  expect(screen.getByText(/Register a file or folder here\./)).toBeTruthy();
  expect(screen.getByRole("button", { name: "Add file" })).toBeTruthy();
  expect(screen.getByText("No file resources registered yet.")).toBeTruthy();
});

it("shows and retries an initial file-resource load failure", async () => {
  fileResourcesLoaded.set(false);
  vi.mocked(api.listTrustedFileResources)
    .mockRejectedValueOnce(new Error("registry unavailable"))
    .mockResolvedValueOnce([]);
  render(FileResourcesSettings);

  expect((await screen.findByRole("alert")).textContent).toContain("registry unavailable");
  expect(screen.queryByText("Loading file resources…")).toBeNull();

  await fireEvent.click(screen.getByRole("button", { name: "Retry file resources" }));
  expect(await screen.findByText("No file resources registered yet.")).toBeTruthy();
});

it("sends backend operation names when granting file access", async () => {
  apps.set([{
    manifest: { app_id: "chat", display_name: "Chat" },
  } as never]);
  vi.mocked(api.listTrustedFileResources).mockResolvedValueOnce([{
    resource_id: "resource-1",
    display_name: "Documents",
    canonical_path: "C:\\Users\\person\\Documents",
    kind: "directory",
    created_at: "2026-07-20T12:00:00Z",
    status: "active",
    watch_enabled: false,
  }]);
  render(FileResourcesSettings);

  await fireEvent.click(await screen.findByRole("checkbox", { name: "List files" }));

  await waitFor(() => expect(api.grantFileResourceAccess).toHaveBeenCalledWith(
    "chat",
    "resource-1",
    ["list"],
  ));

  await fireEvent.click(await screen.findByRole("checkbox", { name: "Read in parts" }));
  await waitFor(() => expect(api.grantFileResourceAccess).toHaveBeenLastCalledWith(
    "chat",
    "resource-1",
    ["read-range"],
  ));
});

const documents = {
  resource_id: "resource-1",
  display_name: "Documents",
  canonical_path: "/documents",
  kind: "directory",
  created_at: "2026-07-20T12:00:00Z",
  status: "active",
  watch_enabled: false,
} satisfies TrustedFileResourceView;

it("shows current access as a checked box and revokes it when unchecked", async () => {
  apps.set([{ manifest: { app_id: "chat", display_name: "Chat" } } as never]);
  const grant = {
    grant_id: "grant-1",
    holder: "chat",
    status: "active",
    scope: { kind: "exact-capability", provider: "com.ma-zierl.host.file-broker", capability: "file.read" },
    data_scope: { kind: "resources", resource_ids: ["resource-1"] },
  } as never;
  vi.mocked(api.listTrustedFileResources).mockResolvedValue([documents]);
  vi.mocked(api.listGrants).mockResolvedValue([]);
  grants.set([grant]);
  render(FileResourcesSettings);

  const read = await screen.findByRole("checkbox", { name: "Read" }) as HTMLInputElement;
  expect(read.checked).toBe(true);
  expect(screen.getByText("Chat may: Read")).toBeTruthy();
  await fireEvent.click(read);

  await waitFor(() => expect(api.revokeGrant).toHaveBeenCalledWith("grant-1"));
  expect(api.grantFileResourceAccess).not.toHaveBeenCalled();
});

const brokerGrant = (over: object) => ({
  grant_id: "grant-1",
  holder: "chat",
  status: "active",
  scope: { kind: "exact-capability", provider: "com.ma-zierl.host.file-broker", capability: "file.read" },
  data_scope: { kind: "resources", resource_ids: ["resource-1"] },
  ...over,
}) as never;

it("does not say there are no files while they are still loading", async () => {
  fileResourcesLoaded.set(false);
  vi.mocked(api.listTrustedFileResources).mockReturnValue(new Promise(() => {}));
  render(FileResourcesSettings);

  expect(screen.getByText("Loading file resources…")).toBeTruthy();
  expect(screen.queryByText("No file resources registered yet.")).toBeNull();
});

it("counts access that a permission for all files gives", async () => {
  apps.set([{ manifest: { app_id: "chat", display_name: "Chat" } } as never]);
  vi.mocked(api.listTrustedFileResources).mockResolvedValue([documents]);
  grants.set([brokerGrant({ data_scope: { kind: "all-resources" } })]);
  render(FileResourcesSettings);

  const read = await screen.findByRole("checkbox", { name: "Read" }) as HTMLInputElement;
  expect([read.checked, read.disabled]).toEqual([true, true]);
  expect(screen.getByText("Chat may: Read")).toBeTruthy();
  expect(screen.queryByText("No app has access yet.")).toBeNull();
  expect(screen.getByRole("button", { name: "Manage permissions of Chat" })).toBeTruthy();
});

it("names the other folders before removing a permission they share", async () => {
  apps.set([{ manifest: { app_id: "chat", display_name: "Chat" } } as never]);
  vi.mocked(api.listTrustedFileResources).mockResolvedValue([
    documents,
    { ...documents, resource_id: "resource-2", display_name: "Invoices" },
  ]);
  const shared = brokerGrant({ data_scope: { kind: "resources", resource_ids: ["resource-1", "resource-2"] } });
  vi.mocked(api.listGrants).mockResolvedValue([shared]);
  grants.set([shared]);
  const ask = vi.fn(() => false);
  vi.stubGlobal("confirm", ask);
  render(FileResourcesSettings);

  const [read] = await screen.findAllByRole("checkbox", { name: "Read" }) as HTMLInputElement[];
  await fireEvent.click(read);

  expect(ask).toHaveBeenCalledWith(expect.stringContaining("Invoices"));
  await waitFor(() => expect(read.checked).toBe(true));
  expect(api.revokeGrant).not.toHaveBeenCalled();
  vi.unstubAllGlobals();
});

it("marks a missing folder and offers no new access to it", async () => {
  apps.set([{ manifest: { app_id: "chat", display_name: "Chat" } } as never]);
  grants.set([]);
  vi.mocked(api.listTrustedFileResources).mockResolvedValue([{ ...documents, status: "missing" }]);
  render(FileResourcesSettings);

  expect(await screen.findByText("Missing")).toBeTruthy();
  expect((screen.getByRole("checkbox", { name: "Read" }) as HTMLInputElement).disabled).toBe(true);
});

it("explains an unusable server path at the field", async () => {
  sessionStorage.setItem("host.remote.url", "http://localhost:1420");
  render(FileResourcesSettings);

  await fireEvent.input(screen.getByLabelText("File or folder path on the Kestral host"), { target: { value: "~/notes" } });
  await fireEvent.click(screen.getByRole("button", { name: "Register host path" }));

  expect((await screen.findByRole("alert")).textContent).toContain("Enter the full path");
  expect(api.registerFileResource).not.toHaveBeenCalled();
});
