import { describe, expect, it } from "vitest";

import { readableResult } from "./toolResult";

describe("readableResult", () => {
  it("lists results that carry titles and web addresses", () => {
    expect(readableResult({
      backend: "wikipedia",
      sources: [{ url: "https://example.org/a", title: "A", excerpt: "About A" }],
    })).toEqual({
      kind: "links",
      links: [{ title: "A", url: "https://example.org/a", host: "example.org", summary: "About A" }],
    });
  });

  it("never turns a non-web address into a link", () => {
    expect(readableResult({ items: [{ title: "x", url: "javascript:alert(1)" }] })).toBeNull();
  });

  it("shows text results as text", () => {
    expect(readableResult("plain")).toEqual({ kind: "text", text: "plain" });
    expect(readableResult([{ type: "text", text: "one" }, { type: "text", text: "two" }]))
      .toEqual({ kind: "text", text: "one\n\ntwo" });
    expect(readableResult({ count: 2 })).toBeNull();
  });
});
