import { writable } from "svelte/store";

/**
 * A waiting routine run the owner asked to look at. Trusted chrome opens its
 * own dialog for it; nothing is approved by writing here.
 */
export const routineReview = writable<string | null>(null);
