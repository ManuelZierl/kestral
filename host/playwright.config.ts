import { defineConfig, devices } from "@playwright/test";

// Runs the built client against the real host-server binary. CI uses the
// Chrome that its image already contains, so no browser is downloaded.
export default defineConfig({
  testDir: "e2e",
  outputDir: "test-results",
  workers: 1,
  timeout: 60_000,
  expect: { timeout: 10_000 },
  forbidOnly: !!process.env.CI,
  reporter: process.env.CI ? [["list"], ["github"]] : "list",
  use: {
    ...devices["Pixel 7"],
    // The full browser: the smaller headless shell accepts any page as
    // installable, so the installability test could never fail in it.
    channel: process.env.KESTRAL_E2E_CHANNEL ?? "chromium",
    screenshot: "only-on-failure",
  },
});
