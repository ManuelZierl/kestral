import type { ConnectorConfigView, Identity, ModelAccess } from "$lib/api";
import { connectorIsCloud } from "$lib/settings/connectorProfiles";

/** What the owner reads. The host decides which one applies, from live grants. */
export const modelAccessCopy: Record<ModelAccess, { label: string; detail: string }> = {
  "local-only": {
    label: "Local-only",
    detail:
      "Model requests stay on this device or your local network. Other apps and tool servers with permission can still use the internet.",
  },
  "cloud-enabled": {
    label: "Cloud-enabled",
    detail: "Model requests can be sent to a cloud provider.",
  },
  none: {
    label: "No model access",
    detail: "No model is available with the current permissions and settings.",
  },
};

/** Preview for a connector that no identity holds yet. */
export function connectorModelAccess(connector: ConnectorConfigView): ModelAccess {
  return connectorIsCloud(connector) ? "cloud-enabled" : "local-only";
}

/**
 * The host refuses to send once a pinned model moved between local and cloud.
 * `zone` is where the model was when the owner approved the identity.
 */
export function modelZoneMoved(identity: Identity): boolean {
  return (
    (identity.zone === "local" && identity.model_access === "cloud-enabled")
    || (identity.zone === "cloud" && identity.model_access === "local-only")
  );
}
