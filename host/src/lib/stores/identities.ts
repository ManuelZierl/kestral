import { writable } from "svelte/store";
import { listIdentities, type Identity } from "$lib/api";
import { workspaceSession } from "./workspace";

export const identities = writable<Identity[]>([]);
export const identitiesLoaded = writable(false);

export function resetIdentities() {
  identities.set([]);
  identitiesLoaded.set(false);
}

export async function refreshIdentities(): Promise<Identity[]> {
  const session = workspaceSession();
  const next = await listIdentities();
  // A response from a disconnected workspace must not repopulate the next one.
  if (session !== workspaceSession()) return [];
  identities.set(next);
  identitiesLoaded.set(true);
  return next;
}
