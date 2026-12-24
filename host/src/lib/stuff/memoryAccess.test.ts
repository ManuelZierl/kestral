import { describe, expect, it } from "vitest";

import type { GrantView } from "$lib/api";
import { missingMemoryGrants } from "$lib/stuff/memoryAccess";

const held = (capability: string, resource_ids: string[]) => ({
  holder: "chat",
  status: "active",
  scope: { kind: "exact-capability", provider: "memory", capability },
  data_scope: { kind: "resources", resource_ids },
}) as unknown as GrantView;

describe("missingMemoryGrants", () => {
  it("asks for exactly one artifact in Chat's namespace, with per-use approval", () => {
    const requests = missingMemoryGrants([], "memory", "artifact-1");
    expect(requests.map((request) => [request.scope, request.data_scope, request.condition])).toEqual([
      [
        { kind: "exact-capability", provider: "memory", capability: "memory.put" },
        { kind: "resources", resource_ids: ["memory-ns:chat", "artifact-1"] },
        "requires-approval",
      ],
      [
        { kind: "exact-capability", provider: "memory", capability: "memory.query" },
        { kind: "resources", resource_ids: ["memory-ns:chat"] },
        "requires-approval",
      ],
    ]);
  });

  it("asks only for what is not held, and another artifact still needs its own permission", () => {
    const grants = [
      held("memory.put", ["memory-ns:chat", "artifact-1"]),
      held("memory.query", ["memory-ns:chat"]),
    ];
    expect(missingMemoryGrants(grants, "memory", "artifact-1")).toEqual([]);
    expect(missingMemoryGrants(grants, "memory", "artifact-2")).toHaveLength(1);
  });
});
