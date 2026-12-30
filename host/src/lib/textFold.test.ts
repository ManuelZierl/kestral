import { expect, it } from "vitest";
import { foldText } from "./textFold";

it("compares text without case, accents and German spelling", () => {
  expect(foldText("Straßen in KÖLN")).toBe("strassen in koln");
  expect(foldText("Ko\u0308ln")).toBe(foldText("Köln"));
});
