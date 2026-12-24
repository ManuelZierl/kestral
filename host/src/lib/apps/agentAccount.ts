import type { AppManifest, SurfaceDeclaration } from "$lib/api";

export const ACCOUNT_STATUS = "agent.account-status";
export const CONNECT = "agent.connect";
export const DISCONNECT = "agent.disconnect";
const APPROVE_ACTION = "agent.approve-action";

/** Mirrors `status_output_schema` in host/src-tauri/src/agent_account.rs. */
export interface AgentAccountStatus {
  state: "signed-in" | "signed-out" | "unknown";
  billing_source: "subscription-quota" | "paid-usage" | "unknown";
  billing_detail?: string;
  model?: string;
  quota?: string;
  notes?: string[];
}

/** Capabilities that serve the engine and its owner, never a model. */
export function isReservedAgentCapability(name: string): boolean {
  return [APPROVE_ACTION, ACCOUNT_STATUS, CONNECT, DISCONNECT].includes(name);
}

/** The surface behind an agent app's Account section in Settings, if any. */
export function agentAccountSurface(manifest: AppManifest): SurfaceDeclaration | undefined {
  return manifest.surfaces.find(
    (surface) =>
      surface.kind === "panel" &&
      surface.intents.some(
        (intent) => intent.provider === manifest.app_id && intent.capability === ACCOUNT_STATUS,
      ),
  );
}
