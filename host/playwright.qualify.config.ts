import base from "./playwright.config";

// Checks against a real model server, run by hand: see docs/contributing.md.
export default { ...base, testDir: "qualify", timeout: 600_000, expect: { timeout: 15_000 } };
