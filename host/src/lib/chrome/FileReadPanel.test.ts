import { cleanup, render, screen } from "@testing-library/svelte";
import { afterEach, expect, it } from "vitest";
import FileReadPanel from "./FileReadPanel.svelte";

afterEach(cleanup);

const read = { resource_name: "Papers", relative_path: "report.pdf", total_bytes: 3 << 20, limit_bytes: 8 << 20 };

it("names the file and its whole size", () => {
  render(FileReadPanel, { read });
  const panel = screen.getByRole("region", { name: "File to be read" }).textContent;
  expect(panel).toContain("Reads the whole file (3.0 MB)");
  expect(panel).toContain("In folder: Papers");
  expect(panel).toContain("File name: report.pdf");
});

it("does not call a cut read the whole file", () => {
  render(FileReadPanel, { read: { ...read, limit_bytes: 1 << 20 } });
  const panel = screen.getByRole("region").textContent;
  expect(panel).toContain("Reads the first 1.0 MB of a file with 3.0 MB");
  expect(panel).not.toContain("whole");
});

it("says so when the size is unknown", () => {
  render(FileReadPanel, { read: { ...read, relative_path: "", total_bytes: null } });
  expect(screen.getByRole("region").textContent).toContain("could not check the size");
});
