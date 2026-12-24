import { describe, expect, it } from "vitest";
import { credentialName } from "$lib/settings/profileCommands";

describe("credentialName", () => {
  it("names a model provider once instead of repeating internal ids", () => {
    expect(
      credentialName({ owner: "llm-provider", name: "llm_profile:llm-provider/work:api_key" }, []),
    ).toBe("Model provider “work” (API key)");
  });
});
