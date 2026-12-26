import { fireEvent, render, screen } from "@testing-library/svelte";
import { beforeEach, expect, it, vi } from "vitest";

const host = vi.hoisted(() => ({ remote: false }));
const { open, save, importPortableProfile, exportPortableProfile } = vi.hoisted(() => ({
  open: vi.fn(),
  save: vi.fn(),
  importPortableProfile: vi.fn(),
  exportPortableProfile: vi.fn(),
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({ open, save }));
vi.mock("$lib/hostTransport", async (importOriginal) => ({
  ...(await importOriginal<typeof import("$lib/hostTransport")>()),
  isRemoteTransport: () => host.remote,
}));
vi.mock("$lib/api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("$lib/api")>()),
  getActiveKestralProfile: vi.fn(async () => ({
    profile_id: "profile-work", display_name: "Work", slug: "work", root: "/tmp/work",
    created_at: "2026-08-09T00:00:00Z", current_runtime: true,
    selected_for_next_launch: true, source: "managed", launch_args: ["--profile", "work"],
    restart_instructions: "Restart Kestral with: --profile work",
  })),
  getPortableRecoveryStatus: vi.fn(async () => null),
  importPortableProfile,
  exportPortableProfile,
}));

import { CommandError } from "$lib/commandError";
import PortableTransfer from "./PortableTransfer.svelte";

beforeEach(() => {
  vi.clearAllMocks();
  host.remote = false;
  importPortableProfile.mockResolvedValue({
    target: "preview", restart_required: false, restart_instructions: "",
    apps: [{ id: "com.example.app", display_name: "Example", version: "1.0.0", package_digest: "abc" }],
    secrets: [{ owner: "llm-provider", name: "api-key" }],
    file_resources: [{ resource_id: "resource-1", display_name: "Notes", kind: "directory" }],
  });
});

it("validates an archive before enabling target selection", async () => {
  open.mockResolvedValue("/tmp/workspace.kestral-portable.zip");
  render(PortableTransfer);

  await fireEvent.click(screen.getByRole("button", { name: "Choose archive" }));

  expect(await screen.findByText("Archive verified")).toBeTruthy();
  expect(importPortableProfile).toHaveBeenCalledWith("/tmp/workspace.kestral-portable.zip", { kind: "preview" });
  expect(screen.getByText("1 to re-enter")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Import as new profile" })).toBeTruthy();
});

it("requires the exact overwrite confirmation", async () => {
  open.mockResolvedValue("/tmp/workspace.kestral-portable.zip");
  render(PortableTransfer);
  await fireEvent.click(screen.getByRole("button", { name: "Choose archive" }));
  await screen.findByText("Archive verified");
  await fireEvent.click(screen.getByLabelText("Overwrite the current profile after restart"));

  const submit = screen.getByRole("button", { name: "Schedule overwrite and restart" }) as HTMLButtonElement;
  expect(submit.disabled).toBe(true);
  await fireEvent.input(screen.getByLabelText(/Type RESTORE work to confirm/), { target: { value: "RESTORE work" } });
  expect(submit.disabled).toBe(false);
});

it("asks before an export replaces a file on the host", async () => {
  host.remote = true;
  exportPortableProfile
    .mockRejectedValueOnce(new CommandError("export_file_exists", "reworded", false))
    .mockResolvedValueOnce({ path: "/srv/w.zip", sha256: "a", size: 1, files: 1, excluded_secrets: 0, reinstall_apps: 0 });
  render(PortableTransfer);
  await fireEvent.input(screen.getByLabelText("Host save path"), { target: { value: "/srv/w.zip" } });
  await fireEvent.click(screen.getByRole("button", { name: "Export workspace" }));
  expect(exportPortableProfile).toHaveBeenLastCalledWith("/srv/w.zip", false);

  await fireEvent.click(await screen.findByRole("button", { name: "Replace that file" }));
  expect(exportPortableProfile).toHaveBeenLastCalledWith("/srv/w.zip", true);
  expect(await screen.findByText("Portable workspace created")).toBeTruthy();
});

it("explains an unusable short name for the imported profile at its field", async () => {
  open.mockResolvedValue("/tmp/workspace.kestral-portable.zip");
  render(PortableTransfer);
  await fireEvent.click(screen.getByRole("button", { name: "Choose archive" }));
  await screen.findByText("Archive verified");
  await fireEvent.input(screen.getByLabelText(/Short name/), { target: { value: "Bad Name" } });
  await fireEvent.click(screen.getByRole("button", { name: "Import as new profile" }));

  expect(screen.getByRole("alert").textContent).toContain("Use lowercase letters");
  expect(importPortableProfile).toHaveBeenCalledTimes(1); // The preview only.
});
