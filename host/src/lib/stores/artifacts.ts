import { get, writable } from "svelte/store";
import {
  grantArtifactAccess,
  listArtifacts,
  purgeArtifact,
  setArtifactRetention,
  type Artifact,
  type ArtifactAccessTarget,
} from "$lib/api";
import { refreshGrants } from "$lib/stores/grants";
import { workspaceSession } from "$lib/stores/workspace";

export const artifacts = writable<Artifact[]>([]);
export const artifactsLoaded = writable(false);

let nextArtifactsSequence = 0;
let appliedArtifactsSequence = 0;

export function resetArtifacts() {
  appliedArtifactsSequence = ++nextArtifactsSequence;
  artifacts.set([]);
  artifactsLoaded.set(false);
}

async function loadArtifacts(invalidateOlder: boolean): Promise<Artifact[]> {
  const sequence = ++nextArtifactsSequence;
  if (invalidateOlder) {
    // A thread already references data absent from the current snapshot. Older
    // in-flight reads are now known stale and must not turn that gap into a
    // false "unavailable" claim if this refresh fails.
    appliedArtifactsSequence = sequence;
    artifactsLoaded.set(false);
  }
  const next = await listArtifacts();
  if (sequence < appliedArtifactsSequence) return next;
  appliedArtifactsSequence = sequence;
  artifacts.set(next);
  artifactsLoaded.set(true);
  return next;
}

export async function refreshArtifacts(): Promise<void> {
  await loadArtifacts(false);
}

export async function purgePayload(id: string) {
  const session = workspaceSession();
  const tombstone = await purgeArtifact(id);
  if (session !== workspaceSession()) return;
  appliedArtifactsSequence = ++nextArtifactsSequence;
  artifacts.update(items => items.map(item => item.artifact_id === id ? tombstone : item));
}

export async function changeRetention(kind: string, days: number | null) {
  const session = workspaceSession();
  await setArtifactRetention(kind, days);
  if (session !== workspaceSession()) return;
  artifacts.set([]);
  await loadArtifacts(true);
}

export async function grantArtifactAccessAndRefresh(
  holder: string,
  target: ArtifactAccessTarget,
): Promise<void> {
  await grantArtifactAccess(holder, target);
  await refreshGrants(true);
}

export async function synchronizeArtifactReferences(artifactIds: string[]): Promise<void> {
  if (artifactIds.length === 0) return;
  const available = new Set(get(artifacts).map((artifact) => artifact.artifact_id));
  if (artifactIds.every((artifactId) => available.has(artifactId))) return;
  await loadArtifacts(true);
}
