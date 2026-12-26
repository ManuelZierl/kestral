import type { PortableSecretRecovery, InstalledApp } from "$lib/api";

/** How to start the standalone backend with another profile. */
export function serverStartSteps(slug: string): { start: string; pair: string } {
  return {
    start: `host-server --profile ${slug}`,
    pair: `host-server owner pair --profile ${slug}`,
  };
}

/** A credential to re-enter, named the way Settings names it. */
export function credentialName(secret: PortableSecretRecovery, apps: InstalledApp[]): string {
  const profile = /^llm_profile:(.+):(api_key|oauth)$/.exec(secret.name);
  if (profile) {
    const name = profile[1].replace(/^llm-provider\//, "");
    return `Model provider “${name}” (${profile[2] === "oauth" ? "sign-in" : "API key"})`;
  }
  if (secret.name === "active_api_key") return "Active model provider (API key)";
  const owner = apps.find((app) => app.manifest.app_id === secret.owner)?.manifest.display_name;
  return `${owner ?? secret.owner}: ${secret.name.replace(/[_:]+/g, " ")}`;
}

/** What is wrong with a short name for a new profile, if anything is. */
export function shortNameProblem(slug: string, taken: string[] = []): string | null {
  if (!/^[a-z0-9]([a-z0-9-]*[a-z0-9])?$/.test(slug)) {
    return "Use lowercase letters, digits and hyphens, not starting or ending with a hyphen.";
  }
  return taken.includes(slug) ? "Another profile already has this short name." : null;
}
