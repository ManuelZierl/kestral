import { fireEvent, render, screen } from "@testing-library/svelte";
import { beforeEach, expect, it, vi } from "vitest";

const host = vi.hoisted(() => ({ remote: false }));
vi.mock("$lib/hostTransport", async (importOriginal) => ({
  ...(await importOriginal<typeof import("$lib/hostTransport")>()),
  isRemoteTransport: () => host.remote,
  listenHostStateScope: async () => () => {},
}));
vi.mock("$lib/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("$lib/api")>();
  return {
    ...actual,
    getActiveKestralProfile: vi.fn(async () => ({
      profile_id: "profile-active",
      display_name: "Work profile",
      slug: "work",
      root: "/tmp/kestral/profiles/profile-active",
      created_at: "2026-07-18T00:00:00Z",
      current_runtime: true,
      selected_for_next_launch: false,
      source: "managed",
      launch_args: ["--profile", "work"],
      restart_instructions: "Restart Kestral with: --profile work",
    })),
    listKestralProfiles: vi.fn(async () => [
      {
        profile_id: "profile-active",
        display_name: "Work profile",
        slug: "work",
        root: "/tmp/kestral/profiles/profile-active",
        created_at: "2026-07-18T00:00:00Z",
        current_runtime: true,
        selected_for_next_launch: false,
        source: "managed",
        launch_args: ["--profile", "work"],
        restart_instructions: "Restart Kestral with: --profile work",
      },
      {
        profile_id: "profile-archive",
        display_name: "Archive profile",
        slug: "archive",
        root: "/tmp/kestral/profiles/profile-archive",
        created_at: "2026-07-17T00:00:00Z",
        current_runtime: false,
        selected_for_next_launch: true,
        source: "managed",
        launch_args: ["--profile", "archive"],
        restart_instructions: "Restart Kestral with: --profile archive",
      },
      {
        profile_id: "profile-old",
        display_name: "Old profile",
        slug: "old",
        root: "/tmp/kestral/profiles/profile-old",
        created_at: "2026-07-16T00:00:00Z",
        current_runtime: false,
        selected_for_next_launch: false,
        source: "managed",
        launch_args: ["--profile", "old"],
        restart_instructions: "Restart Kestral with: --profile old",
      },
    ]),
    createKestralProfile: vi.fn(async (request) => ({
      profile_id: "profile-new",
      display_name: request.display_name,
      slug: request.slug,
      root: "/tmp/kestral/profiles/profile-new",
      created_at: "2026-07-18T01:00:00Z",
      current_runtime: false,
      selected_for_next_launch: true,
      source: "managed",
      launch_args: ["--profile", request.slug],
      restart_instructions: `Restart Kestral with: --profile ${request.slug}`,
    })),
    deleteKestralProfile: vi.fn(async () => undefined),
  };
});

import { createKestralProfile } from "$lib/api";
import KestralProfileSettings from "./KestralProfileSettings.svelte";

beforeEach(() => {
  vi.clearAllMocks();
  host.remote = false;
});

it("distinguishes the runtime profile from the next-launch selection", async () => {
  render(KestralProfileSettings);

  expect(await screen.findByRole("heading", { name: "Work profile" })).toBeTruthy();
  await fireEvent.click(screen.getAllByText("Profile details")[0]);
  expect(screen.getByText("Restart Kestral with: --profile work")).toBeTruthy();
  expect(screen.getAllByText("Next launch").length).toBeGreaterThan(0);
  expect(screen.getByRole("button", { name: "Create profile" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Delete Old profile" })).toBeTruthy();
});

it("opens the create form and delete confirmation", async () => {
  render(KestralProfileSettings);

  await fireEvent.click(screen.getByRole("button", { name: "Create profile" }));
  expect(screen.getByRole("heading", { name: "Create profile" })).toBeTruthy();
  await fireEvent.input(screen.getByLabelText("Name"), { target: { value: "Personal Work" } });
  expect((screen.getByLabelText("Short name") as HTMLInputElement).value).toBe("personal-work");

  await fireEvent.click(screen.getByRole("button", { name: "Delete Old profile" }));
  expect(screen.getByPlaceholderText("Old profile")).toBeTruthy();
  expect(screen.getByText(/permanently removes the profile's chats, artifacts, apps and their data/)).toBeTruthy();
});

it("explains an unusable short name at its field", async () => {
  render(KestralProfileSettings);
  await screen.findByRole("heading", { name: "Old profile" });
  await fireEvent.click(screen.getByRole("button", { name: "Create profile" }));
  await fireEvent.input(screen.getByLabelText("Name"), { target: { value: "Work" } });
  const slug = screen.getByLabelText(/Short name/);

  for (const [value, problem] of [["Bad Name", "Use lowercase letters"], ["old", "already has this short name"]]) {
    await fireEvent.input(slug, { target: { value } });
    await fireEvent.click(screen.getByRole("button", { name: "Create profile" }));
    expect(screen.getByRole("alert").textContent).toContain(problem);
    expect(slug.getAttribute("aria-invalid")).toBe("true");
  }
  expect(createKestralProfile).not.toHaveBeenCalled();
});

it("gives the exact server commands for a new profile, including pairing", async () => {
  host.remote = true;
  render(KestralProfileSettings);
  await fireEvent.click(screen.getByRole("button", { name: "Create profile" }));
  await fireEvent.input(screen.getByLabelText("Name"), { target: { value: "Personal" } });
  await fireEvent.click(screen.getByRole("button", { name: "Create profile" }));

  const notice = (await screen.findByText("Restart required")).parentElement;
  expect(notice?.textContent).toContain("host-server --profile personal");
  expect(notice?.textContent).toContain("host-server owner pair --profile personal");
  expect(screen.queryByText("Next launch")).toBeNull();
});
