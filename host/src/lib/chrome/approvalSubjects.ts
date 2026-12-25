// Names for the things an approval is about. Names are read from the host's own
// records; the ids stay available beside them. Text an app chose for itself is
// marked as such rather than stated as fact.

import type {
  AppStatusView,
  Artifact,
  CapabilityRef,
  DataScope,
  Identity,
  TrustedFileResourceView,
} from "$lib/api";
import { dataScopeLabel } from "$lib/system/dataScopeLabel";

export interface ApprovalDirectory {
  apps: AppStatusView[];
  artifacts: Artifact[];
  resources: TrustedFileResourceView[];
  identities: Identity[];
}

export const EMPTY_DIRECTORY: ApprovalDirectory = {
  apps: [],
  artifacts: [],
  resources: [],
  identities: [],
};

const FILE_BROKER = "com.ma-zierl.host.file-broker";
const ARTIFACTS = "com.ma-zierl.kestral-artifacts";

/** Kestral's own wording for the actions of the apps it ships with. */
const HOST_ACTIONS: Record<string, string> = {
  "com.ma-zierl.host.file-broker/file.list": "List the files in a folder",
  "com.ma-zierl.host.file-broker/file.read": "Read a file",
  "com.ma-zierl.host.file-broker/file.create-or-replace": "Create or replace a file",
  "com.ma-zierl.host.file-broker/file.delete": "Delete a file",
  "com.ma-zierl.kestral-artifacts/artifacts.query": "Search your artifacts",
  "com.ma-zierl.kestral-artifacts/artifacts.read": "Read an artifact",
  "com.ma-zierl.host.permissions/permissions.propose_grant": "Propose a permission for you to review",
  "com.ma-zierl.host.permissions/permissions.list_active": "List the permissions that are in force",
  "com.ma-zierl.host.permissions/permissions.list_requestable": "List the permissions that can be asked for",
  "llm-provider/llm.generate": "Send a request to a model",
  "chat/chat.inject_user_context": "Add text to your next chat message",
};

export function hostActionTitle(capability: CapabilityRef): string | null {
  return HOST_ACTIONS[`${capability.provider}/${capability.capability}`] ?? null;
}

/** A readable name for an action, for places that show the exact id beside it. */
export function actionTitle(capability: CapabilityRef): string {
  const known = hostActionTitle(capability);
  if (known) return known;
  const words = capability.capability.split(/[^\p{L}\p{N}]+/u).filter(Boolean).join(" ");
  return words === "" ? capability.capability : words.charAt(0).toUpperCase() + words.slice(1);
}

export interface AppSubject {
  id: string;
  name: string;
  /** What the host knows about where this app comes from. */
  provenance: string | null;
  /** The app chose this name itself. */
  selfNamed: boolean;
}

export function appSubject(id: string, fallbackName: string, directory: ApprovalDirectory): AppSubject {
  const identity = directory.identities.find((entry) => entry.id === id);
  if (identity) {
    return { id, name: identity.display_name, provenance: "One of your identities", selfNamed: false };
  }
  const app = directory.apps.find((entry) => entry.id === id);
  if (app?.bundled) {
    return { id, name: app.display_name, provenance: "Part of Kestral", selfNamed: false };
  }
  const provenance = id.startsWith("mcp-")
    ? "A tool server you connected"
    : app
      ? signatureLine(app)
      : null;
  return { id, name: app?.display_name ?? fallbackName, provenance, selfNamed: true };
}

function signatureLine(app: AppStatusView): string {
  switch (app.signature) {
    case "trusted":
      return `Signed by ${app.publisher ?? "a publisher"}, whose key you trust`;
    case "valid-unknown-key":
      return "Signed with a key you have not trusted";
    case "invalid":
      return "Package signature is invalid";
    case "revoked":
      return "Signed with a revoked key";
    case "bundled":
      return "Part of Kestral";
    case "unsigned":
      return "Unsigned package";
    default:
      return `Unknown package signature: ${app.signature}`;
  }
}

export interface Named {
  id: string;
  name: string;
}

/** What an app keeps for itself: "tasks saved by Daily Review". */
export function appDataName(id: string, appName: (appId: string) => string | undefined): string | null {
  const data = /^app-data:([^:]+):(.+)$/.exec(id);
  return data ? `${data[2]} saved by ${appName(data[1]) ?? data[1]}` : null;
}

/** A registered file or folder, an artifact, app data, an identity or a model. */
export function namedResource(id: string, directory: ApprovalDirectory): Named | null {
  const resource = directory.resources.find((entry) => entry.resource_id === id);
  if (resource) {
    return { id, name: `${resource.kind === "file" ? "File" : "Folder"} “${resource.display_name}”` };
  }
  const artifact = directory.artifacts.find((entry) => entry.artifact_id === id);
  if (artifact) {
    const producer = artifact.provenance.produced_by;
    return { id, name: `Artifact “${artifact.title}” (title written by ${producer})` };
  }
  const identity = directory.identities.find((entry) => entry.id === id);
  if (identity) return { id, name: `Identity “${identity.display_name}”` };
  const data = appDataName(id, (appId) => directory.apps.find((app) => app.id === appId)?.display_name);
  if (data) return { id, name: data };
  if (id.startsWith("llm-profile:")) return { id, name: `Model provider “${id.slice("llm-profile:".length).replace(/^llm-provider\//, "")}”` };
  if (id === "llm-zone:local") return { id, name: "Models on this computer" };
  if (id === "llm-zone:cloud") return { id, name: "Cloud models" };
  return null;
}

export interface ScopeText {
  summary: string;
  /** Exact ids, shown on request. */
  ids: string[];
}

const LISTED = 3;

export function scopeText(
  scope: DataScope,
  provider: string,
  directory: ApprovalDirectory,
): ScopeText {
  if (scope.kind === "none") return { summary: dataScopeLabel(scope), ids: [] };
  if (scope.kind === "all-resources") {
    if (provider === ARTIFACTS) {
      return { summary: `All current and future artifacts (${directory.artifacts.length} now)`, ids: [] };
    }
    if (provider === FILE_BROKER) {
      return {
        summary: `All current and future registered files and folders (${directory.resources.length} now)`,
        ids: [],
      };
    }
    return { summary: dataScopeLabel(scope), ids: [] };
  }
  const ids = scope.resource_ids;
  const named = ids.map((id) => namedResource(id, directory)?.name ?? id);
  if (ids.length <= LISTED) return { summary: named.join(", "), ids };
  const noun = ids.every((id) => directory.artifacts.some((entry) => entry.artifact_id === id))
    ? "artifacts"
    : "items";
  return {
    summary: `${ids.length} ${noun}: ${named.slice(0, LISTED).join(", ")} and ${ids.length - LISTED} more`,
    ids,
  };
}

/** Known things an action input refers to by id. */
export function mentionedSubjects(input: string, directory: ApprovalDirectory): Named[] {
  const ids = [
    ...directory.resources.map((entry) => entry.resource_id),
    ...directory.artifacts.map((entry) => entry.artifact_id),
    ...directory.identities.map((entry) => entry.id),
    ...(input.match(/(?<=")app-data:[^"\\]+(?=")/g) ?? []),
  ];
  return ids
    .filter((id) => input.includes(`"${id}"`))
    .map((id) => namedResource(id, directory))
    .filter((named): named is Named => named !== null);
}

export function sizeLabel(bytes: number): string {
  if (bytes < 1024) return `${bytes} bytes`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

/** The opening of a longer text an app wrote, usually for a model. */
export function firstSentence(text: string, limit = 160): string {
  const sentence = /^.*?[.!?](?=\s|$)/s.exec(text.trim())?.[0] ?? text.trim();
  return sentence.length <= limit ? sentence : `${sentence.slice(0, limit).trimEnd()}…`;
}
