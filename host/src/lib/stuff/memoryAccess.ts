import type { DataScope, GrantEditorRequest, GrantView, InstalledApp } from "$lib/api";
import { dataScopeCovers, scopeCovers } from "$lib/apps/appMetadata";
import { CHAT_APP_ID } from "$lib/stuff/artifactAccess";

/** Installed apps that copy artifacts into memory under the host's scoped-memory contract. */
export function memoryProviders(apps: InstalledApp[]): { id: string; name: string }[] {
  return apps
    .filter((app) => app.manifest.capabilities.some((capability) =>
      capability.name === "memory.put" && capability.input_schema["x-kestral-memory-v1"] === true))
    .map((app) => ({ id: app.manifest.app_id, name: app.manifest.display_name }));
}

/**
 * The permissions Chat still lacks to copy this artifact into its private
 * namespace and to search it: exact capability, exact resources, per-use approval.
 */
export function missingMemoryGrants(
  grants: GrantView[],
  provider: string,
  artifactId: string,
): GrantEditorRequest[] {
  const namespace = `memory-ns:${CHAT_APP_ID}`;
  const wanted: [string, string[], string][] = [
    ["memory.put", [namespace, artifactId], "Copy one artifact into Chat's memory"],
    ["memory.query", [namespace], "Search Chat's memory"],
  ];
  return wanted.flatMap(([capability, resource_ids, reason]) => {
    const scope = { kind: "exact-capability" as const, provider, capability };
    const data_scope: DataScope = { kind: "resources", resource_ids };
    const held = grants.some((grant) =>
      grant.status === "active"
      && grant.holder === CHAT_APP_ID
      && scopeCovers(scope, grant.scope)
      && dataScopeCovers(data_scope, grant.data_scope));
    return held ? [] : [{
      holder: CHAT_APP_ID,
      scope,
      data_scope,
      condition: "requires-approval" as const,
      duration: { kind: "non-expiring" as const },
      reason,
      allow_all_provider_scope: false,
      acknowledge_less_interactive_mcp: false,
    }];
  });
}
