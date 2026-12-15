import type { InstalledApp, SurfaceDeclaration } from "$lib/api";

export interface ResolvedChatExtension {
  app: InstalledApp;
  surface: SurfaceDeclaration;
}

/// Locale-independent identity order: app ID, then surface name. Used where a
/// slot mounts only one contribution, so an app cannot win selection by
/// choosing a display name.
export function compareExtensionIdentity(
  left: ResolvedChatExtension,
  right: ResolvedChatExtension,
): number {
  const byApp = compareCodeUnits(left.app.manifest.app_id, right.app.manifest.app_id);
  return byApp !== 0 ? byApp : compareCodeUnits(left.surface.name, right.surface.name);
}

function compareCodeUnits(left: string, right: string): number {
  return left < right ? -1 : left > right ? 1 : 0;
}

/** Resolve only exact, version-compatible contributions for a declared slot. */
export function resolveChatExtensions(
  apps: InstalledApp[],
  pointName: string,
): ResolvedChatExtension[] {
  const chat = apps.find((app) => app.manifest.app_id === "chat");
  const point = chat?.manifest.extension_points.find((candidate) => candidate.name === pointName);
  if (!chat || !point) return [];

  return apps
    .flatMap((app) =>
      app.manifest.extension_contributions
        .filter(
          (contribution) =>
            contribution.target_app === chat.manifest.app_id &&
            contribution.extension_point === point.name &&
            contribution.contract_version === point.contract_version,
        )
        .map((contribution) => ({
          app,
          surface: app.manifest.surfaces.find((surface) => surface.name === contribution.surface),
        })),
    )
    .filter((extension): extension is ResolvedChatExtension => extension.surface !== undefined)
    .sort((left, right) =>
      left.app.manifest.display_name.localeCompare(right.app.manifest.display_name),
    );
}
