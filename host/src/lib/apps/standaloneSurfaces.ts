import type { AppManifest, SurfaceDeclaration } from "$lib/api";
import { agentAccountSurface } from "$lib/apps/agentAccount";

export function standaloneSurfaces(manifest: AppManifest): SurfaceDeclaration[] {
  const contributed = new Set(manifest.extension_contributions.map((item) => item.surface));
  // Settings shows this one; it is not an app screen of its own.
  const account = agentAccountSurface(manifest);
  return manifest.surfaces.filter(
    (surface) =>
      surface !== account && (surface.kind === "dashboard" || !contributed.has(surface.name)),
  );
}
