import type { InstalledApp } from "$lib/api";

/** An app's display name, or a readable id once it has been removed. */
export function appName(apps: InstalledApp[], appId: string): string {
  const app = apps.find((candidate) => candidate.manifest.app_id === appId);
  if (app) return app.manifest.display_name;
  // An empty list has not loaded yet; nothing is known to be removed.
  return apps.length === 0 ? appId : `removed app ${appId}`;
}
