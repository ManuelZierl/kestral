import { describe, expect, it } from "vitest";
import { themes } from "$lib/design/colors";
import { readabilityError, unreadablePairs } from "$lib/design/contrast";

describe("readability of color profiles", () => {
  it("accepts the built-in themes", () => {
    expect(unreadablePairs(themes.light)).toEqual([]);
    expect(unreadablePairs(themes.dark)).toEqual([]);
  });

  it("refuses text that disappears into the page, also through transparency", () => {
    expect(readabilityError({ ...themes.light, text: "#fdfdfd" })).toContain("Text on surface raised");
    expect(readabilityError({ ...themes.light, text: "rgba(0, 0, 0, 0.05)" })).not.toBeNull();
  });
});
