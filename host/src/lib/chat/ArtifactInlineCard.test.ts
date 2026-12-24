import { render, screen } from "@testing-library/svelte";
import { describe, expect, it } from "vitest";

import ArtifactInlineCard from "$lib/chat/ArtifactInlineCard.svelte";

const card = { id: "a", title: "search result", type: "web-sources", available: true };

describe("ArtifactInlineCard", () => {
  it("keeps raw data collapsed and shows readable text directly", () => {
    render(ArtifactInlineCard, { artifact: { ...card, preview: '{\n  "sources": []\n}' }, openArtifacts: () => {} });
    expect(screen.getByText("Show data").closest("details")?.open).toBe(false);
  });

  it("does not collapse text", () => {
    render(ArtifactInlineCard, { artifact: { ...card, preview: "Three results." }, openArtifacts: () => {} });
    expect(screen.queryByText("Show data")).toBeNull();
  });
});
