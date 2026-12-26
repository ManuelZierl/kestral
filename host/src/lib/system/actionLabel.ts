import type { CapabilityRef, GrantScope, Identity, InstalledApp } from "$lib/api";
import { humanName } from "$lib/apps/humanName";
import { hostActionTitle, isBundledApp } from "$lib/chrome/approvalSubjects";

export interface Names {
  apps: InstalledApp[];
  identities: Identity[];
}

/**
 * An app in a notice or in Activity. Only the names of Kestral's own apps and
 * of the owner's identities stand alone; an app that named itself keeps its id.
 */
export function holderLabel(appId: string, names: Names): string {
  const identity = names.identities.find((entry) => entry.id === appId);
  if (identity) return identity.display_name;
  const app = names.apps.find((entry) => entry.manifest.app_id === appId);
  if (!app) return appId;
  return isBundledApp(appId) ? app.manifest.display_name : `${app.manifest.display_name} (${appId})`;
}

/** "Read a file", or "Create task (Daily Review)" for an app's own action. */
export function actionLabel(capability: CapabilityRef, names: Names): string {
  const title = hostActionTitle(capability);
  if (title) return title;
  const app = names.apps.find((entry) => entry.manifest.app_id === capability.provider);
  return `${humanName(capability.capability)} (${app?.manifest.display_name ?? capability.provider})`;
}

/** What a permission allows: one action, or everything one app offers. */
export function scopeTitle(scope: GrantScope, names: Names): string {
  if (scope.kind === "exact-capability") return actionLabel(scope, names);
  const app = names.apps.find((entry) => entry.manifest.app_id === scope.provider);
  return `All actions of ${app?.manifest.display_name ?? scope.provider}`;
}

export function grantUseLabel(
  notice: { app_id: string; capability: CapabilityRef },
  names: Names,
): string {
  const { app_id, capability } = notice;
  // An app may call itself like one of Kestral's; its id tells them apart.
  const action = capability.provider === app_id || isBundledApp(capability.provider)
    ? actionLabel(capability, names)
    : `${humanName(capability.capability)} · ${holderLabel(capability.provider, names)}`;
  return `${holderLabel(app_id, names)} used: ${action}`;
}
