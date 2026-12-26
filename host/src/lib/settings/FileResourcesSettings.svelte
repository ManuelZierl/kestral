<script lang="ts">
  import { onMount } from "svelte";
  import { open } from "@tauri-apps/plugin-dialog";
  import { isRemoteTransport } from "$lib/hostTransport";
  import { setFileResourceWatch } from "$lib/api";
  import { apps } from "$lib/stores/apps";
  import { openAppPermissions } from "$lib/stores/navigation";
  import { grants, refreshGrants, revokeGrantAndRefresh } from "$lib/stores/grants";
  import {
    grantFileResourceAccessAndRefresh,
    fileResources,
    fileResourcesLoaded,
    registerFileResourceAndRefresh,
    removeFileResourceAndRefresh,
    refreshFileResources,
  } from "$lib/stores/fileResources";
  import type { FileResourceGrantOperation, TrustedFileResourceView } from "$lib/api";
  import { confirmAction } from "$lib/confirmAction";

  const FILE_BROKER_APP_ID = "com.ma-zierl.host.file-broker";
  const OPERATIONS: { operation: FileResourceGrantOperation; capability: string; label: string }[] = [
    { operation: "list", capability: "file.list", label: "List files" },
    { operation: "read", capability: "file.read", label: "Read" },
    { operation: "read-range", capability: "file.read-range", label: "Read in parts" },
    { operation: "create-or-replace", capability: "file.create-or-replace", label: "Create or replace files" },
    { operation: "delete", capability: "file.delete", label: "Delete files" },
  ];

  let error = $state<string | null>(null);
  let busyResourceId = $state<string | null>(null);
  let deleteConfirmId = $state<string | null>(null);
  let selectedHolders = $state<Record<string, string>>({});
  let hostResourcePath = $state("");
  let initialLoadFailed = $state(false);
  let pathError = $state<string | null>(null);

  onMount(() => void loadResources());

  async function loadResources() {
    error = null;
    initialLoadFailed = false;
    try {
      await refreshFileResources();
    } catch (failure) {
      initialLoadFailed = true;
      error = String(failure);
    }
  }

  function resourceGrants(resource: TrustedFileResourceView) {
    return $grants.filter(
      (grant) =>
        grant.status === "active"
        && grant.scope.kind === "exact-capability"
        && grant.scope.provider === FILE_BROKER_APP_ID
        && grant.data_scope.kind === "resources"
        && grant.data_scope.resource_ids.includes(resource.resource_id),
    );
  }

  function holderName(holder: string) {
    return $apps.find((app) => app.manifest.app_id === holder)?.manifest.display_name ?? holder;
  }

  function selectedHolder(resourceId: string) {
    return selectedHolders[resourceId]
      ?? ($apps.find((app) => app.manifest.app_id === "chat") ?? $apps[0])?.manifest.app_id
      ?? "";
  }

  function grantsFor(resource: TrustedFileResourceView, holder: string, capability: string) {
    return resourceGrants(resource).filter(
      (grant) =>
        grant.holder === holder
        && grant.scope.kind === "exact-capability"
        && grant.scope.capability === capability,
    );
  }

  /** Active permissions that reach this resource without naming it alone. */
  function broadGrants(resource: TrustedFileResourceView) {
    return $grants.filter(
      (grant) =>
        grant.status === "active"
        && grant.scope.provider === FILE_BROKER_APP_ID
        && (grant.data_scope.kind === "all-resources"
          || (grant.scope.kind === "all-provider-capabilities"
            && grant.data_scope.kind === "resources"
            && grant.data_scope.resource_ids.includes(resource.resource_id))),
    );
  }

  function broadlyAllowed(resource: TrustedFileResourceView, holder: string, capability: string) {
    return broadGrants(resource).some(
      ({ holder: owner, scope }) =>
        owner === holder && (scope.kind === "all-provider-capabilities" || scope.capability === capability),
    );
  }

  function accessSummary(resource: TrustedFileResourceView) {
    const held = [...resourceGrants(resource), ...broadGrants(resource)];
    return [...new Set(held.map((grant) => grant.holder))].map((holder) => ({
      holder,
      broad: OPERATIONS.some(({ capability }) => broadlyAllowed(resource, holder, capability)),
      allowed: OPERATIONS.filter(({ capability }) =>
        grantsFor(resource, holder, capability).length > 0 || broadlyAllowed(resource, holder, capability))
        .map(({ label }) => label)
        .join(", "),
    }));
  }

  /** Names of the other files and folders these permissions cover. */
  function alsoCovered(resource: TrustedFileResourceView, held: ReturnType<typeof grantsFor>): string[] {
    const ids = held.flatMap(({ data_scope }) => data_scope.kind === "resources" ? data_scope.resource_ids : []);
    return [...new Set(ids)]
      .filter((id) => id !== resource.resource_id)
      .map((id) => $fileResources.find((entry) => entry.resource_id === id)?.display_name ?? id);
  }

  async function pickResourcePath(directory: boolean) {
    error = null;
    try {
      const selected = await open({
        directory,
        multiple: false,
        title: directory ? "Choose a folder to broker" : "Choose a file to broker",
      });
      if (typeof selected !== "string" || selected.trim().length === 0) return;
      await registerResourcePath(selected);
    } catch (failure) {
      error = String(failure);
    }
  }

  async function registerResourcePath(path: string) {
    const trimmed = path.trim();
    if (busyResourceId !== null) return;
    error = null;
    pathError = null;
    if (!trimmed) {
      pathError = "Enter the full path of a file or folder on the host.";
      return;
    }
    if (trimmed === "~" || trimmed.startsWith("~/")) {
      pathError = "~ is not expanded. Enter the full path.";
      return;
    }
    busyResourceId = "registering";
    try {
      await registerFileResourceAndRefresh(trimmed);
      await refreshGrants(true);
      hostResourcePath = "";
    } catch (failure) {
      if (isRemoteTransport()) pathError = String(failure);
      else error = String(failure);
    } finally {
      busyResourceId = null;
    }
  }

  async function removeResource(resourceId: string) {
    error = null;
    busyResourceId = resourceId;
    try {
      await removeFileResourceAndRefresh(resourceId);
      deleteConfirmId = null;
      await refreshGrants(true);
    } catch (failure) {
      error = String(failure);
    } finally {
      busyResourceId = null;
    }
  }

  async function setAccess(
    resource: TrustedFileResourceView,
    operation: (typeof OPERATIONS)[number],
    input: HTMLInputElement,
  ) {
    const resourceId = resource.resource_id;
    const holder = selectedHolder(resourceId);
    error = null;
    busyResourceId = resourceId;
    try {
      if (input.checked) {
        await grantFileResourceAccessAndRefresh(holder, resourceId, [operation.operation]);
      } else {
        const held = grantsFor(resource, holder, operation.capability);
        const others = alsoCovered(resource, held);
        if (
          others.length > 0
          && !(await confirmAction(
            `This permission also covers ${others.join(", ")}. `
            + `Remove it from ${holderName(holder)} for all of them?`,
          ))
        ) return;
        for (const grant of held) {
          await revokeGrantAndRefresh(grant.grant_id);
        }
      }
      await refreshGrants(true);
    } catch (failure) {
      error = String(failure);
    } finally {
      busyResourceId = null;
      // The box states what is granted, not what was clicked.
      input.checked = grantsFor(resource, holder, operation.capability).length > 0;
    }
  }

  async function toggleWatch(resource: TrustedFileResourceView) {
    error = null;
    busyResourceId = resource.resource_id;
    try {
      await setFileResourceWatch(resource.resource_id, !resource.watch_enabled);
      await refreshFileResources();
    } catch (failure) {
      error = String(failure);
    } finally {
      busyResourceId = null;
    }
  }
</script>

<div class="file-resources">
  <p class="hint">
    Register a file or folder here. Apps only see safe resource views; the canonical path stays in this trusted settings screen.
  </p>

  {#if isRemoteTransport()}
    <form class="host-path" novalidate onsubmit={(event) => { event.preventDefault(); void registerResourcePath(hostResourcePath); }}>
      <label for="host-resource-path">File or folder path on the Kestral host</label>
      <div class="toolbar">
        <input
          id="host-resource-path"
          bind:value={hostResourcePath}
          placeholder="/home/user/Documents"
          autocomplete="off"
          disabled={busyResourceId === "registering"}
          aria-invalid={pathError !== null}
          aria-describedby={pathError ? "host-resource-path-error" : undefined}
        />
        <button type="submit" disabled={busyResourceId === "registering"}>Register host path</button>
      </div>
      {#if pathError}
        <p id="host-resource-path-error" class="error" role="alert">{pathError}</p>
      {/if}
    </form>
  {:else}
    <div class="toolbar">
      <button type="button" onclick={() => void pickResourcePath(false)}>Add file</button>
      <button type="button" onclick={() => void pickResourcePath(true)}>Add folder</button>
    </div>
  {/if}

  {#if !$fileResourcesLoaded && !initialLoadFailed}
    <p class="loading" role="status">Loading file resources…</p>
  {/if}

  <div class="resource-grid">
    {#each $fileResources as resource (resource.resource_id)}
      <article class="resource-card" aria-labelledby={`resource-${resource.resource_id}`}>
        <header class="resource-header">
          <div>
            <h3 id={`resource-${resource.resource_id}`}>{resource.display_name}</h3>
            <p>Resource ID: <code>{resource.resource_id}</code></p>
            <p>
              {resource.kind}
              <span class:removing={resource.status !== "active"} class="status">
                {resource.status === "missing" ? "Missing" : resource.status}
              </span>
            </p>
          </div>
          <div class="resource-actions">
            {#if deleteConfirmId === resource.resource_id}
              <span class="confirm-inline">
                Remove this resource?
                <button type="button" class="danger" onclick={() => void removeResource(resource.resource_id)}>
                  Yes
                </button>
                <button type="button" onclick={() => (deleteConfirmId = null)}>No</button>
              </span>
            {:else}
              <button
                type="button"
                class="danger"
                disabled={busyResourceId === resource.resource_id}
                onclick={() => (deleteConfirmId = resource.resource_id)}
              >
                Remove
              </button>
            {/if}
          </div>
        </header>

        {#if resource.status === "missing"}
          <p class="missing">
            It was moved or deleted, so apps cannot use it. Restore it, or remove it here and add it again.
          </p>
        {/if}

        <details class="trusted-path">
          <summary>Trusted path</summary>
          <p>{resource.canonical_path}</p>
        </details>

        <fieldset class="access">
          <legend>App access</legend>
          <label class="holder">
            Allow
            <select
              value={selectedHolder(resource.resource_id)}
              onchange={(event) =>
                (selectedHolders = {
                  ...selectedHolders,
                  [resource.resource_id]: event.currentTarget.value,
                })}
            >
              {#each $apps as app (app.manifest.app_id)}
                <option value={app.manifest.app_id}>{app.manifest.display_name}</option>
              {/each}
            </select>
            to:
          </label>
          <div class="operations">
            {#each OPERATIONS as operation (operation.operation)}
              {@const broad = broadlyAllowed(resource, selectedHolder(resource.resource_id), operation.capability)}
              {@const held = broad || grantsFor(resource, selectedHolder(resource.resource_id), operation.capability).length > 0}
              <label>
                <input
                  type="checkbox"
                  checked={held}
                  disabled={broad || $apps.length === 0 || busyResourceId === resource.resource_id || (!held && resource.status !== "active")}
                  onchange={(event) => void setAccess(resource, operation, event.currentTarget)}
                />
                {operation.label}
              </label>
            {/each}
          </div>
          {#each accessSummary(resource) as entry (entry.holder)}
            <p class="held">{holderName(entry.holder)} may: {entry.allowed}</p>
            {#if entry.broad}
              <p class="empty">
                Part of this comes from a broader permission.
                <button type="button" onclick={() => openAppPermissions(entry.holder)}>
                  Manage permissions of {holderName(entry.holder)}
                </button>
              </p>
            {/if}
          {:else}
            <p class="empty">No app has access yet.</p>
          {/each}
        </fieldset>

        {#if resource.kind === "directory"}
          <label class="watch">
            <input
              type="checkbox"
              role="switch"
              checked={resource.watch_enabled}
              disabled={busyResourceId === resource.resource_id}
              onchange={(event) => {
                event.currentTarget.checked = resource.watch_enabled;
                void toggleWatch(resource);
              }}
            />
            <span>
              Watch for file changes
              <small>Added, changed and deleted files can start routines. Contents are not read.</small>
            </span>
          </label>
        {/if}
      </article>
    {:else}
      {#if $fileResourcesLoaded && !initialLoadFailed}
        <p class="empty">No file resources registered yet.</p>
      {/if}
    {/each}
  </div>

  {#if error}
    <p class="error" role="alert">{error}</p>
    {#if initialLoadFailed}
      <button type="button" onclick={() => void loadResources()}>Retry file resources</button>
    {/if}
  {/if}
</div>

<style>
  .file-resources {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 0.9rem;
  }
  .hint {
    margin: 0;
    color: var(--color-text-muted);
  }
  .toolbar {
    display: flex;
    flex-wrap: wrap;
    gap: 0.6rem;
  }
  .host-path {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 0.4rem;
  }
  .host-path label {
    font-weight: 600;
  }
  .host-path input {
    flex: 1 1 18rem;
    min-width: 0;
    min-height: 2.5rem;
    padding: 0.55em 0.7em;
    border: 1px solid var(--color-border);
    border-radius: 0.4rem;
    color: var(--color-text);
    background: var(--color-surface-raised);
    font: inherit;
  }
  .toolbar button,
  .resource-actions button,
  .confirm-inline button {
    border: 1px solid var(--color-border-strong);
    border-radius: 10px;
    background: var(--color-surface-raised);
    color: var(--color-text);
    padding: 0.55rem 0.8rem;
  }
  .danger {
    border-color: var(--color-danger-border);
    background: var(--color-danger-soft);
    color: var(--color-danger-text);
  }
  .loading,
  .empty {
    margin: 0;
    color: var(--color-text-muted);
  }
  .resource-grid {
    display: grid;
    gap: 0.9rem;
    grid-template-columns: repeat(auto-fit, minmax(min(100%, 18rem), 1fr));
  }
  .resource-card {
    min-width: 0;
    border: 1px solid var(--color-border);
    border-radius: 16px;
    padding: 0.95rem;
    background: var(--color-surface);
    display: grid;
    gap: 0.85rem;
  }
  .resource-header {
    display: flex;
    justify-content: space-between;
    gap: 0.75rem;
    flex-wrap: wrap;
  }
  .resource-header h3 {
    margin: 0;
    font-size: 1rem;
  }
  .resource-header code {
    overflow-wrap: anywhere;
    user-select: all;
  }
  .resource-header p {
    margin: 0.15rem 0 0;
    color: var(--color-text-muted);
    display: flex;
    gap: 0.5rem;
    flex-wrap: wrap;
    align-items: center;
  }
  .status {
    border-radius: 999px;
    padding: 0.1rem 0.5rem;
    background: var(--color-success-soft);
    color: var(--color-success-text);
    font-size: 0.72rem;
    font-weight: 700;
  }
  .status.removing {
    background: var(--color-warning-soft);
    color: var(--color-warning-text);
  }
  .resource-actions {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    flex-wrap: wrap;
  }
  .trusted-path {
    border: 1px solid var(--color-border-subtle);
    border-radius: 12px;
    padding: 0.6rem 0.7rem;
  }
  .trusted-path summary {
    cursor: pointer;
    color: var(--color-text-muted);
  }
  .trusted-path p {
    margin: 0.5rem 0 0;
    overflow-wrap: anywhere;
    color: var(--color-text);
  }
  .missing,
  .held {
    margin: 0;
  }
  .missing {
    color: var(--color-warning-text);
  }
  .access {
    display: grid;
    gap: 0.5rem;
    min-width: 0;
    margin: 0;
    border: 1px solid var(--color-border-subtle);
    border-radius: 12px;
    padding: 0.65rem 0.75rem;
  }
  .access legend {
    font-weight: 600;
  }
  .holder,
  .operations,
  .operations label,
  .watch {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.5rem;
  }
  .operations {
    gap: 0.5rem 1rem;
  }
  .operations label {
    min-height: 1.5rem;
  }
  .holder select {
    flex: 1 1 8rem;
    min-width: 0;
    min-height: 2rem;
    border: 1px solid var(--color-border);
    border-radius: 0.4rem;
    color: var(--color-text);
    background: var(--color-surface-raised);
    font: inherit;
  }
  .held {
    color: var(--color-text-muted);
  }
  .watch {
    flex-wrap: nowrap;
  }
  .watch small {
    display: block;
    color: var(--color-text-muted);
  }
  .watch input {
    appearance: none;
    flex: none;
    position: relative;
    width: 2.75rem;
    height: 1.5rem;
    margin: 0;
    border: 1px solid var(--color-border-strong);
    border-radius: 999px;
    background: var(--color-surface-raised);
    cursor: pointer;
  }
  .watch input::after {
    content: "";
    position: absolute;
    top: 0.15rem;
    left: 0.15rem;
    width: 1.05rem;
    height: 1.05rem;
    border-radius: 50%;
    background: var(--color-text-muted);
    transition: transform 0.15s;
  }
  .watch input:checked {
    border-color: var(--color-success-text);
    background: var(--color-success-soft);
  }
  .watch input:checked::after {
    transform: translateX(1.25rem);
    background: var(--color-success-text);
  }
  .error {
    margin: 0;
    color: var(--color-danger-text);
  }
</style>
