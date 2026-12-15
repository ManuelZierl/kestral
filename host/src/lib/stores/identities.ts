import { writable } from "svelte/store";
import { listIdentities, type Identity } from "$lib/api";

export const identities = writable<Identity[]>([]);
export const identitiesLoaded = writable(false);

export async function refreshIdentities(): Promise<Identity[]> {
  const next = await listIdentities();
  identities.set(next);
  identitiesLoaded.set(true);
  return next;
}
