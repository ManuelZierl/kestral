<script lang="ts">
  import { onDestroy, onMount, tick } from "svelte";
  import type {
    GrantCondition,
    GrantDuration,
    GrantEditorRequest,
    GrantRequest,
    GrantScope,
    GrantView,
    PackagePermissionRequest,
  } from "$lib/api";
  import { listPackagePermissionRequests } from "$lib/api";
  import GrantTable from "$lib/grants/GrantTable.svelte";
  import LoadingIndicator from "$lib/shell/LoadingIndicator.svelte";
  import { apps, appsLoaded } from "$lib/stores/apps";
  import { grants, grantsLoaded } from "$lib/stores/grants";
  import {
    issueEditorGrantAndRefresh,
    replaceGrantAndRefresh,
    requestManifestGrantAndRefresh,
    requestPackagePermissionAndRefresh,
    revokeGrantAndRefresh,
  } from "$lib/stores/grants";
  import { dataScopeLabel } from "$lib/system/dataScopeLabel";
  import {
    conditionLabel,
    groupPermissions,
    scopeKey,
    unavailable,
    type PermissionEntry,
  } from "$lib/settings/permissionsModel";
  import { parseExpiry, secondsToExpiry, type ExpiryUnit } from "$lib/settings/grantExpiry";
  import { permissionTarget } from "$lib/stores/navigation";
  import { scrollTargetIntoView } from "$lib/a11y/scroll";
  import { appDataName, EMPTY_DIRECTORY, hostActionTitle, namedResource } from "$lib/chrome/approvalSubjects";
  import { humanName } from "$lib/apps/humanName";
  import { scopeLabel } from "$lib/system/scopeLabel";
  import ActionIcon from "$lib/settings/ActionIcon.svelte";
  import ResourcePicker from "$lib/settings/ResourcePicker.svelte";
  import StoredEntries from "$lib/chrome/StoredEntries.svelte";
  import { artifacts, artifactsLoaded } from "$lib/stores/artifacts";
  import { fileResources, fileResourcesLoaded, refreshFileResources } from "$lib/stores/fileResources";
  import { hostConfig } from "$lib/stores/config";

  const ARTIFACTS_APP_ID = "com.ma-zierl.kestral-artifacts";

  let packageRequests = $state<PackagePermissionRequest[]>([]);
  onMount(() => {
    void (async () => {
      try {
        packageRequests = (await listPackagePermissionRequests()) ?? [];
      } catch {
        // The manifests' own requests are still listed.
      }
    })();
    if (!$fileResourcesLoaded) void refreshFileResources()?.catch(() => {});
  });

  const world = $derived({
    apps: $apps,
    files: $fileResourcesLoaded ? $fileResources.map((entry) => entry.resource_id) : null,
    providers: $hostConfig ? Object.keys($hostConfig.connectors) : null,
    artifacts: $artifactsLoaded
      ? $artifacts.filter((entry) => !entry.purge).map((entry) => entry.artifact_id)
      : null,
  });
  const groups = $derived(
    groupPermissions($grants, $apps, packageRequests)
      .map((group) => ({
        ...group,
        entries: group.entries.filter(
          (entry) => entry.current.status === "active" || !unavailable(entry, world)?.remove,
        ),
      }))
      .filter((group) => group.entries.length > 0 || group.neverGranted.length > 0),
  );
  /** Set when a link asked about an app that has nothing to show. */
  let nothingFor = $state<string | null>(null);

  /** The package asking on `holder`'s behalf, if the manifest itself does not. */
  function packageRequest(holder: string, request: GrantRequest): PackagePermissionRequest | null {
    const key = scopeKey(request.scope, request.data_scope);
    const matches = (other: GrantRequest) => scopeKey(other.scope, other.data_scope) === key;
    const own = $apps.find((app) => app.manifest.app_id === holder)?.manifest.grant_requests;
    if (own?.some(matches)) return null;
    return packageRequests.find((entry) => entry.holder === holder && matches(entry.request)) ?? null;
  }

  function appName(appId: string): string {
    return $apps.find((app) => app.manifest.app_id === appId)?.manifest.display_name ?? appId;
  }

  function requestPermission(holder: string, request: GrantRequest): Promise<void> {
    const fromPackage = packageRequest(holder, request);
    return fromPackage
      ? requestPackagePermissionAndRefresh(fromPackage)
      : requestManifestGrantAndRefresh(holder, request);
  }
  let handledTargetRequest = 0;
  let highlightedGrantId = $state<string | null>(null);
  let highlightedAppId = $state<string | null>(null);
  let highlightTimer: ReturnType<typeof setTimeout> | null = null;
  const grantRows = new Map<string, HTMLElement>();
  const appGroups = new Map<string, HTMLDetailsElement>();

  function entryGrantIds(entry: PermissionEntry): string[] {
    return [entry.current.grant_id, ...entry.history.map((grant) => grant.grant_id)];
  }

  function registerGrantRow(node: HTMLElement, grantIds: string[]) {
    let registered = grantIds;
    const add = (ids: string[]) => ids.forEach((grantId) => grantRows.set(grantId, node));
    const remove = (ids: string[]) => ids.forEach((grantId) => {
      if (grantRows.get(grantId) === node) grantRows.delete(grantId);
    });
    add(registered);
    return {
      update(next: string[]) {
        remove(registered);
        registered = next;
        add(registered);
      },
      destroy() {
        remove(registered);
      },
    };
  }

  function registerAppGroup(node: HTMLDetailsElement, appId: string) {
    appGroups.set(appId, node);
    return {
      update(nextAppId: string) {
        if (appGroups.get(appId) === node) appGroups.delete(appId);
        appId = nextAppId;
        appGroups.set(appId, node);
      },
      destroy() {
        if (appGroups.get(appId) === node) appGroups.delete(appId);
      },
    };
  }

  $effect(() => {
    const target = $permissionTarget;
    if (!target || target.request === handledTargetRequest) return;
    if (target.kind === "grant") {
      const match = groups
        .flatMap((group) => group.entries)
        .find((entry) => entryGrantIds(entry).includes(target.grantId));
      if (!match) return;
    }
    // An app's permissions include those other apps would hold to use it.
    let appIds: string[] = [];
    if (target.kind === "app") {
      if (!$appsLoaded || !$grantsLoaded) return;
      appIds = [
        target.appId,
        ...packageRequests.filter((entry) => entry.app_id === target.appId).map((entry) => entry.holder),
      ].filter((appId) => groups.some((group) => group.appId === appId));
      if (appIds.length === 0) {
        nothingFor = appName(target.appId);
        return;
      }
    }
    nothingFor = null;

    handledTargetRequest = target.request;
    highlightedGrantId = target.kind === "grant" ? target.grantId : null;
    highlightedAppId = appIds[0] ?? null;
    if (highlightTimer) clearTimeout(highlightTimer);
    void tick().then(() => {
      const row = target.kind === "grant" ? grantRows.get(target.grantId) : undefined;
      const group = target.kind === "app"
        ? appGroups.get(appIds[0])
        : row?.closest("details");
      for (const appId of appIds) {
        const other = appGroups.get(appId);
        if (other) other.open = true;
      }
      if (group) group.open = true;
      const focusTarget = row ?? group ?? null;
      focusTarget?.focus({ preventScroll: true });
      scrollTargetIntoView(focusTarget);
    });
    highlightTimer = setTimeout(() => {
      highlightedGrantId = null;
      highlightedAppId = null;
      permissionTarget.update((current) => current?.request === target.request ? null : current);
    }, 3000);
  });

  onDestroy(() => {
    if (highlightTimer) clearTimeout(highlightTimer);
  });

  function providerName(scope: GrantScope): string {
    const app = $apps.find((candidate) => candidate.manifest.app_id === scope.provider);
    return app?.manifest.display_name ?? scope.provider;
  }

  function actionTitle(scope: GrantScope): string {
    return scope.kind === "exact-capability"
      ? `${providerName(scope)}: ${hostActionTitle(scope) ?? humanName(scope.capability)}`
      : `${providerName(scope)}: all current and future actions`;
  }

  function permissionActionTitle(entry: PermissionEntry): string {
    const title = actionTitle(entry.scope);
    return entry.current.data_scope.kind === "resources"
      ? `${title} for ${dataAccessLabel(entry.scope.provider, entry.current.data_scope)}`
      : title;
  }

  function dataAccessLabel(provider: string, scope: GrantView["data_scope"]): string {
    if (provider !== ARTIFACTS_APP_ID) {
      if (scope.kind !== "resources") return dataScopeLabel(scope);
      const directory = { ...EMPTY_DIRECTORY, resources: $fileResources, artifacts: $artifacts };
      return scope.resource_ids
        .map((id) => appDataName(id, appName) ?? namedResource(id, directory)?.name ?? dataScopeLabel({ kind: "resources", resource_ids: [id] }))
        .join(", ");
    }
    if (scope.kind === "none") return "No artifact access";
    if (scope.kind === "all-resources") return "All current and future artifacts";
    return `${scope.resource_ids.length} selected ${scope.resource_ids.length === 1 ? "artifact" : "artifacts"}`;
  }

  function expiryText(grant: GrantView): string {
    if (grant.status !== "active") {
      return `Issued ${new Date(grant.issued_at).toLocaleString()}`;
    }
    return grant.expires_at
      ? `Expires ${new Date(grant.expires_at).toLocaleString()}`
      : "Never expires";
  }

  function entryKey(appId: string, entry: PermissionEntry): string {
    return `${appId}::${scopeKey(entry.scope, entry.current.data_scope)}`;
  }

  // -- Row actions (edit in place / revoke / grant again) --------------------

  // Busy state is tracked per row (by entry key), not globally, so acting on
  // one permission never disables or freezes the others. The custom-permission
  // builder has its own flag for the same reason.
  let busyKeys = $state(new Set<string>());
  let customBusy = $state(false);
  let rowError = $state<{ key: string; message: string } | null>(null);

  // The inline editor: opened for exactly one row, either replacing an active
  // grant or re-granting an inactive one.
  let editingKey = $state<string | null>(null);
  let editingMode = $state<"replace" | "regrant">("replace");
  let editCondition = $state<GrantCondition>("requires-approval");
  let editMcpAcknowledged = $state(false);
  let editExpiryValue = $state("");
  let editExpiryUnit = $state<ExpiryUnit>("hours");
  let editAllArtifacts = $state(false);
  let editResourceIds = $state<string[]>([]);

  // Revoke is destructive (the app loses access immediately), so it goes
  // through the same lightweight inline confirm as other one-click destructive
  // actions in Settings: only one row confirms at a time, the safe choice
  // ("Keep") gets default focus, and Escape cancels.
  let confirmingRevokeKey = $state<string | null>(null);

  // Moves focus into dynamically revealed controls (the inline revoke
  // confirm's safe "Keep" choice, the inline editor's first field) without
  // the `autofocus` attribute (flagged by svelte-check's a11y rule).
  function focusOnMount(node: HTMLElement) {
    node.focus();
  }

  function cancelRevokeOnEscape(event: KeyboardEvent) {
    if (event.key === "Escape") {
      confirmingRevokeKey = null;
    }
  }

  function openEditor(appId: string, entry: PermissionEntry, mode: "replace" | "regrant") {
    editingKey = entryKey(appId, entry);
    editingMode = mode;
    editCondition = entry.current.condition;
    editMcpAcknowledged = false;
    editAllArtifacts = entry.current.data_scope.kind === "all-resources";
    editResourceIds = entry.current.data_scope.kind === "resources"
      ? [...entry.current.data_scope.resource_ids]
      : [];
    if (entry.current.status === "active" && entry.current.expires_at) {
      const seconds = Math.max(
        1,
        Math.round((Date.parse(entry.current.expires_at) - Date.now()) / 1000),
      );
      const expiry = secondsToExpiry(seconds);
      editExpiryValue = expiry.value;
      editExpiryUnit = expiry.unit;
    } else {
      editExpiryValue = "";
      editExpiryUnit = "hours";
    }
    rowError = null;
  }

  function closeEditor() {
    editingKey = null;
    rowError = null;
  }

  // Escape closes the inline editor from anywhere inside it (listening on the
  // form itself trips svelte-check's noninteractive-interaction a11y rule).
  $effect(() => {
    if (editingKey === null) return;
    const onKeydown = (event: KeyboardEvent) => {
      if (event.key === "Escape") closeEditor();
    };
    window.addEventListener("keydown", onKeydown);
    return () => window.removeEventListener("keydown", onKeydown);
  });

  function editorDuration(): GrantDuration | null {
    const parsed = parseExpiry(editExpiryValue, editExpiryUnit);
    if (parsed.kind === "never") return { kind: "non-expiring" };
    if (parsed.kind === "invalid") return null;
    return { kind: "expires-after", seconds: parsed.seconds };
  }

  async function runRowAction(key: string, action: () => Promise<void>) {
    busyKeys.add(key);
    rowError = null;
    try {
      await action();
    } catch (caught) {
      rowError = { key, message: caught instanceof Error ? caught.message : String(caught) };
    } finally {
      busyKeys.delete(key);
    }
  }

  async function applyEditor(appId: string, entry: PermissionEntry) {
    const key = entryKey(appId, entry);
    const duration = editorDuration();
    if (!duration) {
      rowError = { key, message: "Enter a whole number of minutes, hours, or days — or leave empty for never." };
      return;
    }
    const dataScope = entry.scope.provider === ARTIFACTS_APP_ID && editAllArtifacts
      ? { kind: "all-resources" as const }
      : entry.current.data_scope;
    const scopedLlm = entry.scope.provider === "llm-provider";
    const editedLlmScope = !scopedLlm
      ? dataScope
      : editResourceIds.length > 0
        ? { kind: "resources" as const, resource_ids: [...editResourceIds] }
        : { kind: "none" as const };
    if (entry.scope.provider === ARTIFACTS_APP_ID && dataScope.kind === "none") {
      rowError = {
        key,
        message: "Choose all artifacts, or open Artifacts and allow individual items.",
      };
      return;
    }
    const request: GrantEditorRequest = {
      holder: appId,
      scope: entry.scope,
      condition: editCondition,
      duration,
      reason:
        editingMode === "replace"
          ? "Adjusted from the permissions page"
          : "Granted again from the permissions page",
      allow_all_provider_scope: entry.scope.kind === "all-provider-capabilities",
      acknowledge_less_interactive_mcp: editMcpAcknowledged,
       data_scope: editedLlmScope,
    };
    await runRowAction(key, async () => {
      if (editingMode === "replace") {
        await replaceGrantAndRefresh(entry.current.grant_id, request);
      } else {
        await issueEditorGrantAndRefresh(request);
      }
      editingKey = null;
    });
  }

  async function revoke(appId: string, entry: PermissionEntry) {
    await runRowAction(entryKey(appId, entry), () => revokeGrantAndRefresh(entry.current.grant_id));
  }

  async function grantAgain(appId: string, entry: PermissionEntry) {
    if (entry.declared) {
      await runRowAction(entryKey(appId, entry), () =>
        requestPermission(appId, entry.declared as GrantRequest),
      );
    } else {
      openEditor(appId, entry, "regrant");
    }
  }

  async function grantDeclared(appId: string, request: GrantRequest) {
    await runRowAction(`${appId}::declared::${scopeKey(request.scope, request.data_scope)}`, () =>
      requestPermission(appId, request),
    );
  }

  // -- Custom permission builder (collapsed; for permissions no manifest asks for)

  let customHolder = $state("");
  let customProvider = $state("");
  let customCapability = $state("");
  let customCondition = $state<GrantCondition>("requires-approval");
  let customMcpAcknowledged = $state(false);
  let customExpiryValue = $state("");
  let customExpiryUnit = $state<ExpiryUnit>("hours");
  let customReason = $state("");
  let customAllProvider = $state(false);
  let customAllArtifacts = $state(false);
  let customResourceIds = $state<string[]>([]);
  let customNamespaceIds = $state("");
  let resourceError = $state("");
  let expiryError = $state("");
  let customSaved = $state("");
  let customError = $state("");

  $effect(() => {
    if (!customHolder && $apps[0]) customHolder = $apps[0].manifest.app_id;
    if (!customProvider && $apps[0]) customProvider = $apps[0].manifest.app_id;
  });
  const customCapabilities = $derived(
    $apps.find((app) => app.manifest.app_id === customProvider)?.manifest.capabilities ?? [],
  );
  const scopedMemory = $derived(customCapabilities.some(item =>
    item.name === customCapability && item.input_schema["x-kestral-memory-v1"] === true));
  const scopedProvider = $derived(scopedMemory ||
    [ARTIFACTS_APP_ID, "llm-provider", "com.ma-zierl.host.file-broker"].includes(customProvider));
  $effect(() => {
    if (!customCapabilities.some((item) => item.name === customCapability)) {
      customCapability = customCapabilities[0]?.name ?? "";
    }
  });
  $effect(() => {
    if (customProvider !== ARTIFACTS_APP_ID) customAllArtifacts = false;
    customResourceIds = [];
    resourceError = "";
  });
  // A memory permission is about the holder's own namespace.
  $effect(() => {
    customNamespaceIds = scopedMemory ? `memory-ns:${customHolder}` : "";
  });

  const modelOptions = $derived([
    { id: "llm-zone:local", label: "Models on this computer" },
    { id: "llm-zone:cloud", label: "Cloud models" },
    ...Object.keys($hostConfig?.connectors ?? {}).map((id) => ({
      id: `llm-profile:${id}`,
      label: `Model provider “${id.replace(/^llm-provider\//, "")}”`,
    })),
  ]);
  const artifactOptions = $derived(
    $artifacts.filter((entry) => !entry.purge).map((entry) => ({ id: entry.artifact_id, label: entry.title })),
  );
  const resourceOptions = $derived(
    customProvider === "llm-provider"
      ? modelOptions
      : customProvider === ARTIFACTS_APP_ID
        ? artifactOptions
        : $fileResources.map((entry) => ({
            id: entry.resource_id,
            label: `${entry.kind === "file" ? "File" : "Folder"} “${entry.display_name}”`,
          })),
  );

  async function submitCustom() {
    const parsed = parseExpiry(customExpiryValue, customExpiryUnit);
    const duration: GrantDuration | null =
      parsed.kind === "never"
        ? { kind: "non-expiring" }
        : parsed.kind === "seconds"
          ? { kind: "expires-after", seconds: parsed.seconds }
          : null;
    const ids = scopedMemory
      ? [...new Set([
          ...customNamespaceIds.split(",").map((id) => id.trim()).filter(Boolean),
          ...customResourceIds,
        ])]
      : [...customResourceIds];
    customError = "";
    customSaved = "";
    resourceError = "";
    expiryError = duration ? "" : "Enter a whole number, or leave empty for no expiry.";
    if (scopedMemory) {
      const own = `memory-ns:${customHolder}`;
      const shared = "memory-ns:shared.";
      const names = ids.filter((id) => id.startsWith("memory-ns:"));
      const stranger = names.find((id) => id !== own && !(id.startsWith(shared) && id !== shared));
      if (stranger || names.length === 0) {
        resourceError = stranger
          ? `“${stranger}” is not this app's memory. Use ${own}, or a shared one such as ${shared}budget.`
          : `Include the app's own memory, ${own}, or a shared one.`;
      }
    } else if (scopedProvider && !customAllArtifacts && !ids.length) {
      resourceError = customProvider === ARTIFACTS_APP_ID
        ? "Choose access to all artifacts, or tick individual artifacts."
        : "Tick at least one.";
    }
    if (resourceError || !duration) return;
    if (!customHolder || !customProvider || (!customAllProvider && !customCapability)) {
      customError = "Choose installed apps and an action.";
      return;
    }
    const scope: GrantScope = customAllProvider
      ? { kind: "all-provider-capabilities", provider: customProvider }
      : { kind: "exact-capability", provider: customProvider, capability: customCapability };
    customBusy = true;
    try {
      await issueEditorGrantAndRefresh({
        holder: customHolder,
        scope,
        data_scope: customAllArtifacts ? { kind: "all-resources" }
          : scopedProvider ? { kind: "resources", resource_ids: ids } : { kind: "none" },
        condition: customCondition,
        duration,
        reason: customReason.trim(),
        allow_all_provider_scope: customAllProvider,
        acknowledge_less_interactive_mcp: customMcpAcknowledged,
      });
      customSaved = `Permission added for ${appName(customHolder)}: ${actionTitle(scope)}.`;
      customReason = "";
      customResourceIds = [];
      customExpiryValue = "";
      customAllProvider = false;
      customAllArtifacts = false;
      customCondition = "requires-approval";
      customMcpAcknowledged = false;
    } catch (caught) {
      customError = caught instanceof Error ? caught.message : String(caught);
    } finally {
      customBusy = false;
    }
  }
</script>

<section class="permissions" aria-label="Permissions">
  {#if !$appsLoaded || !$grantsLoaded}
    <LoadingIndicator fill label="Loading permissions…" />
  {:else}
  {#if nothingFor}
    <p role="status">{nothingFor} holds no permissions and is not asking for any.</p>
  {/if}
  {#each groups as group (group.appId)}
    {@const activeCount = group.entries.filter((entry) => entry.current.status === "active").length}
    {@const inactiveCount = group.entries.length - activeCount}
    <details
      class="app-group"
      class:highlighted={highlightedAppId === group.appId}
      aria-label={`Permissions held by ${group.displayName}`}
      tabindex="-1"
      use:registerAppGroup={group.appId}
    >
      <summary class="chevron">
        <span class="summary-main">
          <span class="app-name">{group.displayName}</span>
          <span class="app-count">{activeCount} active{inactiveCount > 0 ? ` · ${inactiveCount} inactive` : ""}{group.neverGranted.length > 0 ? ` · ${group.neverGranted.length} requested` : ""}</span>
        </span>
      </summary>
      <ul class="entries">
        {#each group.entries as entry (entryKey(group.appId, entry))}
          {@const key = entryKey(group.appId, entry)}
          {@const active = entry.current.status === "active"}
          <li
            class="entry"
            class:inactive={!active}
            class:highlighted={entryGrantIds(entry).includes(highlightedGrantId ?? "")}
            use:registerGrantRow={entryGrantIds(entry)}
            tabindex="-1"
          >
            <div class="entry-row">
              <div class="what">
                <strong title={scopeLabel(entry.scope)}>{actionTitle(entry.scope)}</strong>
                <span class="muted">{dataAccessLabel(entry.scope.provider, entry.current.data_scope)}</span>
              </div>
              <div class="how">
                {#if active}
                  <span class="badge condition condition-{entry.current.condition}">{conditionLabel(entry.current.condition)}</span>
                {:else}
                  <span class="badge off">{entry.current.status === "expired" ? "Expired" : "Revoked"}</span>
                {/if}
                <span class="muted">{expiryText(entry.current)}</span>
              </div>
              <div class="entry-actions">
                {#if active}
                  {#if confirmingRevokeKey === key}
                    <span class="confirm-inline">
                      Revoke access?
                      <button
                        type="button"
                        class="danger"
                        disabled={busyKeys.has(key)}
                        onclick={() => {
                          confirmingRevokeKey = null;
                          void revoke(group.appId, entry);
                        }}
                        onkeydown={cancelRevokeOnEscape}
                      >Revoke</button>
                      <button
                        type="button"
                        use:focusOnMount
                        onclick={() => (confirmingRevokeKey = null)}
                        onkeydown={cancelRevokeOnEscape}
                      >
                        Keep
                      </button>
                    </span>
                  {:else}
                    <button
                      type="button"
                      class="icon-button"
                      disabled={busyKeys.has(key)}
                      aria-expanded={editingKey === key}
                      onclick={() =>
                        editingKey === key ? closeEditor() : openEditor(group.appId, entry, "replace")}
                      aria-label={`Edit ${permissionActionTitle(entry)} for ${group.displayName}`}
                      title="Edit permission"
                    ><ActionIcon name="edit" /></button>
                    <button
                      type="button"
                      class="danger"
                      disabled={busyKeys.has(key)}
                      onclick={() => (confirmingRevokeKey = key)}
                      aria-label={`Revoke ${permissionActionTitle(entry)} for ${group.displayName}`}
                    >Revoke</button>
                  {/if}
                {:else if unavailable(entry, world)}
                  <span class="muted">{unavailable(entry, world)?.reason}</span>
                {:else}
                  <button
                    type="button"
                    disabled={busyKeys.has(key)}
                    onclick={() => void grantAgain(group.appId, entry)}
                    aria-label={`Grant ${permissionActionTitle(entry)} for ${group.displayName} again`}
                  >Grant again</button>
                {/if}
              </div>
            </div>

            {#if entry.current.data_scope.kind === "resources"}
              <StoredEntries ids={entry.current.data_scope.resource_ids} {appName} />
            {/if}
            {#if editingKey === key}
              <form
                class="inline-editor"
                aria-label={`Edit ${permissionActionTitle(entry)}`}
                onsubmit={(event) => {
                  event.preventDefault();
                  void applyEditor(group.appId, entry);
                }}
              >
                {#if entry.scope.provider === ARTIFACTS_APP_ID}
                  <label class="artifact-access">
                    <input bind:checked={editAllArtifacts} type="checkbox" disabled={busyKeys.has(key)} />
                    <span>
                      <strong>All current and future artifacts</strong><br />
                      {#if entry.current.data_scope.kind === "resources"}
                        Leave unchecked to keep access to the selected artifacts only.
                      {:else if entry.current.data_scope.kind === "none"}
                        This permission currently allows actions but no artifacts. Select this option, or use Artifacts to choose individual items.
                      {:else}
                        Chat or another app may list and read artifacts created later too.
                      {/if}
                    </span>
                  </label>
                {/if}
                {#if entry.scope.provider === "llm-provider"}
                  <ResourcePicker
                    legend="Models it may use (none ticked: no model)"
                    options={modelOptions}
                    bind:selected={editResourceIds}
                    empty="No model providers yet."
                    disabled={busyKeys.has(key)}
                  />
                {/if}
                <label>
                  Approval
                  <select bind:value={editCondition} disabled={busyKeys.has(key)} use:focusOnMount>
                    <option value="silent">{conditionLabel("silent")}</option>
                    <option value="notify">{conditionLabel("notify")}</option>
                    <option value="requires-approval">{conditionLabel("requires-approval")}</option>
                  </select>
                </label>
                {#if entry.scope.provider.startsWith("mcp-") && editCondition !== "requires-approval"}
                  <label class="mcp-warning">
                    <input bind:checked={editMcpAcknowledged} type="checkbox" disabled={busyKeys.has(key)} />
                    <span>
                      Future Chat and LLM-driven calls may proceed without asking first. Tool descriptions,
                      conversation content, and external data can influence those calls.
                    </span>
                  </label>
                {/if}
                <label>
                  Expires after
                  <span class="expiry">
                    <input
                      bind:value={editExpiryValue}
                      type="number"
                      min="1"
                      step="1"
                      placeholder="Never"
                      disabled={busyKeys.has(key)}
                      aria-label="expiry amount"
                    />
                    <select bind:value={editExpiryUnit} disabled={busyKeys.has(key)} aria-label="expiry unit">
                      <option value="minutes">minutes</option>
                      <option value="hours">hours</option>
                      <option value="days">days</option>
                    </select>
                  </span>
                </label>
                <span class="editor-actions">
                  <button
                    type="submit"
                    class="primary"
                    disabled={busyKeys.has(key) ||
                      (entry.scope.provider.startsWith("mcp-") &&
                        editCondition !== "requires-approval" &&
                        !editMcpAcknowledged)}
                  >
                    {editingMode === "replace" ? "Apply change" : "Grant permission"}
                  </button>
                  <button type="button" disabled={busyKeys.has(key)} onclick={closeEditor}>Cancel</button>
                </span>
              </form>
            {/if}

            {#if rowError?.key === key}
              <p class="error" role="alert">{rowError.message}</p>
            {/if}

            {#if entry.history.length > 0}
              <details class="history">
                <summary>{entry.history.length} earlier audit {entry.history.length === 1 ? "record" : "records"}</summary>
                <ul>
                  {#each entry.history as fact (fact.grant_id)}
                    <li>
                      <span class="badge off small">{fact.status}</span>
                      {conditionLabel(fact.condition)} · issued {new Date(fact.issued_at).toLocaleString()}
                    </li>
                  {/each}
                </ul>
              </details>
            {/if}
          </li>
        {/each}

        {#each group.neverGranted as request (scopeKey(request.scope, request.data_scope))}
          {@const key = `${group.appId}::declared::${scopeKey(request.scope, request.data_scope)}`}
          {@const gone = unavailable({ scope: request.scope, dataScope: request.data_scope }, world)}
          <li class="entry inactive">
            <div class="entry-row">
              <div class="what">
                <strong title={scopeLabel(request.scope)}>{actionTitle(request.scope)}</strong>
                <span class="muted">{request.reason}</span>
                {#if packageRequest(group.appId, request)}
                  <span class="muted">Asked for by {appName(packageRequest(group.appId, request)!.app_id)}</span>
                {/if}
              </div>
              <div class="how">
                <span class="badge off">Requested, not granted</span>
                <span class="muted">Would be: {conditionLabel(request.condition)}</span>
                <span class="muted">{dataAccessLabel(request.scope.provider, request.data_scope)}</span>
              </div>
              <div class="entry-actions">
                {#if gone}
                  <span class="muted">{gone.reason}</span>
                {:else}
                  <button
                    type="button"
                    disabled={busyKeys.has(key)}
                    onclick={() => void grantDeclared(group.appId, request)}
                    aria-label={`Grant ${actionTitle(request.scope)} for ${group.displayName}`}
                  >Grant</button>
                {/if}
              </div>
            </div>
            {#if rowError?.key === key}
              <p class="error" role="alert">{rowError.message}</p>
            {/if}
          </li>
        {/each}
      </ul>
    </details>
  {:else}
    <p class="muted">No apps are installed yet, so there are no permissions to manage.</p>
  {/each}
  {/if}

  <details class="expander">
    <summary>Add permission</summary>
    <form
      class="custom-form"
      onsubmit={(event) => {
        event.preventDefault();
        void submitCustom();
      }}
    >
      <div class="form-grid">
        <label>App that gets access
          <select bind:value={customHolder} disabled={customBusy}>
            {#each $apps as app}<option value={app.manifest.app_id}>{app.manifest.display_name}</option>{/each}
          </select>
        </label>
        <label>App that provides the action
          <select bind:value={customProvider} disabled={customBusy}>
            {#each $apps as app}<option value={app.manifest.app_id}>{app.manifest.display_name}</option>{/each}
          </select>
        </label>
        {#if !customAllProvider}
          <label>Action
            <select bind:value={customCapability} disabled={customBusy}>
              {#each customCapabilities as item}<option value={item.name}>{hostActionTitle({ provider: customProvider, capability: item.name }) ?? humanName(item.name)} ({item.name})</option>{/each}
            </select>
          </label>
        {:else}
          <div class="scope-summary">
            <span>Action</span>
            <strong>All current and future actions</strong>
          </div>
        {/if}
        {#if scopedMemory}
          <label>Memory name
            <input
              bind:value={customNamespaceIds}
              disabled={customBusy}
              aria-invalid={resourceError ? "true" : undefined}
            />
            <span class="muted">The app's own memory is filled in.</span>
            {#if resourceError}<span class="error" role="alert">{resourceError}</span>{/if}
          </label>
          <ResourcePicker
            legend="Artifacts it may put into this memory (their content is copied)"
            options={artifactOptions}
            bind:selected={customResourceIds}
            empty="There are no artifacts yet."
            disabled={customBusy}
          />
        {:else if scopedProvider && !customAllArtifacts}
          <ResourcePicker
            legend={customProvider === "llm-provider"
              ? "Models"
              : customProvider === ARTIFACTS_APP_ID ? "Artifacts" : "Files and folders"}
            options={resourceOptions}
            bind:selected={customResourceIds}
            empty={customProvider === ARTIFACTS_APP_ID
              ? "There are no artifacts yet."
              : "Nothing is registered yet. Add files under Settings → Files."}
            disabled={customBusy}
            error={resourceError}
          />
        {/if}
        {#if customProvider === ARTIFACTS_APP_ID}
          <label class="artifact-access">
            <input bind:checked={customAllArtifacts} type="checkbox" disabled={customBusy} />
            <span>
              <strong>All current and future artifacts</strong><br />
              Selected-artifact shortcuts are available for Chat on the Artifacts page.
            </span>
          </label>
        {/if}
        <label>Approval
          <select bind:value={customCondition} disabled={customBusy}>
            <option value="silent">{conditionLabel("silent")}</option>
            <option value="notify">{conditionLabel("notify")}</option>
            <option value="requires-approval">{conditionLabel("requires-approval")}</option>
          </select>
        </label>
        {#if customProvider.startsWith("mcp-") && customCondition !== "requires-approval"}
          <label class="mcp-warning">
            <input bind:checked={customMcpAcknowledged} type="checkbox" disabled={customBusy} />
            <span>
              Future Chat and LLM-driven calls may proceed without asking first. Tool descriptions,
              conversation content, and external data can influence those calls.
            </span>
          </label>
        {/if}
        <label>Expires after
          <span class="expiry">
            <input
              bind:value={customExpiryValue}
              type="number"
              min="1"
              step="1"
              placeholder="Never"
              disabled={customBusy}
              aria-label="expiry amount"
              aria-invalid={expiryError ? "true" : undefined}
            />
            <select bind:value={customExpiryUnit} disabled={customBusy} aria-label="expiry unit">
              <option value="minutes">minutes</option>
              <option value="hours">hours</option>
              <option value="days">days</option>
            </select>
          </span>
          {#if expiryError}<span class="error" role="alert">{expiryError}</span>{/if}
        </label>
        <label>Reason (optional)
          <input
            bind:value={customReason}
            maxlength="500"
            placeholder="Added from the permissions page"
            disabled={customBusy}
          />
        </label>
      </div>
      <label class="advanced">
        <input bind:checked={customAllProvider} type="checkbox" disabled={customBusy} />
        <span>
          <strong>Advanced: every action of this app</strong><br />
          This also covers actions the app gains in later versions.
        </span>
      </label>
      {#if customError}<p class="error" role="alert">{customError}</p>{/if}
      {#if customSaved}<p role="status">{customSaved}</p>{/if}
      <div class="actions">
        <button
          type="submit"
          class="primary"
          disabled={customBusy ||
            (customProvider.startsWith("mcp-") &&
              customCondition !== "requires-approval" &&
              !customMcpAcknowledged)}
        >Add permission</button>
      </div>
    </form>
  </details>

  <details class="expander">
    <summary>Audit history</summary>
    <GrantTable />
  </details>
</section>

<style>
  .permissions {
    display: grid;
    /* Wide content scrolls in its own box instead of widening the page. */
    grid-template-columns: minmax(0, 1fr);
    gap: 1rem;
  }
  .muted {
    color: var(--color-text-muted);
  }
  .mcp-warning {
    grid-column: 1 / -1;
    display: flex;
    align-items: flex-start;
    gap: 0.55rem;
    padding: 0.65rem;
    border: 1px solid var(--color-warning-border);
    border-radius: 8px;
    background: var(--color-warning-soft);
    color: var(--color-warning-text);
    font-size: 0.85rem;
    line-height: 1.4;
  }
  .mcp-warning input {
    flex: 0 0 auto;
    margin-top: 0.15em;
  }
  .artifact-access {
    grid-column: 1 / -1;
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    align-items: start;
    gap: 0.55rem;
    padding: 0.65rem;
    border: 1px solid var(--color-warning-border);
    border-radius: 0.65rem;
    background: var(--color-warning-soft);
    color: var(--color-warning-text);
    font-size: 0.85rem;
    line-height: 1.4;
  }
  .artifact-access input {
    margin-top: 0.15em;
  }
  .app-group > summary {
    cursor: pointer;
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 0.35rem 0.6rem;
    justify-content: flex-start;
    min-height: 2.75rem;
    padding: 0.45rem 0;
  }
  .app-group:focus-visible,
  .app-group.highlighted {
    border-radius: 12px;
    outline: 2px solid var(--color-accent);
    outline-offset: 2px;
  }
  .summary-main {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 0.35rem 0.6rem;
  }
  .app-name {
    font-weight: 700;
    font-size: 1rem;
  }
  .app-count {
    font-size: 0.84rem;
    color: var(--color-text-muted);
  }
  .entries {
    list-style: none;
    margin: 0.5rem 0 0;
    padding: 0;
    display: grid;
    gap: 0.5rem;
  }
  .entry {
    border: 1px solid var(--color-border-subtle);
    border-radius: 12px;
    padding: 0.7rem 0.8rem;
    display: grid;
    gap: 0.55rem;
    transition: border-color 160ms ease, background-color 160ms ease, box-shadow 160ms ease;
  }
  .entry.highlighted {
    border-color: var(--color-accent-border);
    background: var(--color-accent-soft);
    box-shadow: 0 0 0 2px var(--color-accent-border);
  }
  .entry:focus {
    outline: 2px solid var(--color-accent);
    outline-offset: 2px;
  }
  .entry.inactive {
    background: var(--color-surface-muted);
  }
  .entry-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.6rem 1rem;
  }
  .what {
    flex: 1 1 14rem;
    min-width: 0;
    display: grid;
    gap: 0.15rem;
  }
  .what .muted {
    font-size: 0.84rem;
    overflow-wrap: anywhere;
  }
  .how {
    flex: 1 1 12rem;
    min-width: 0;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.4rem 0.6rem;
    font-size: 0.88rem;
  }
  .entry-actions {
    display: flex;
    flex-wrap: wrap;
    gap: 0.35rem;
    margin-left: auto;
  }
  .confirm-inline {
    display: inline-flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.4rem;
    color: var(--color-warning-text);
    font-size: 0.85rem;
  }
  .badge {
    display: inline-flex;
    border-radius: 999px;
    padding: 0.2rem 0.55rem;
    font-size: 0.76rem;
    font-weight: 700;
    white-space: nowrap;
  }
  /* By how much happens without the owner: not asking stands out. */
  .condition-requires-approval {
    background: var(--color-success-soft);
    color: var(--color-success-text);
  }
  .condition-notify {
    background: var(--color-accent-soft);
    color: var(--color-text);
  }
  .condition-silent {
    background: var(--color-warning-soft);
    color: var(--color-warning-text);
  }
  .badge.off {
    border: 1px solid var(--color-border);
    color: var(--color-text-muted);
  }
  .badge.small {
    font-size: 0.7rem;
    text-transform: uppercase;
  }
  .inline-editor {
    display: flex;
    flex-wrap: wrap;
    align-items: end;
    gap: 0.6rem 0.75rem;
    padding: 0.65rem;
    border: 1px solid var(--color-border);
    border-radius: 10px;
    background: var(--color-surface-muted);
  }
  .inline-editor label {
    flex: 1 1 10rem;
    min-width: 0;
  }
  .inline-editor .artifact-access {
    flex-basis: 100%;
  }
  .editor-actions {
    display: flex;
    flex-wrap: wrap;
    gap: 0.35rem;
  }
  .history summary {
    cursor: pointer;
    font-size: 0.84rem;
    color: var(--color-text-muted);
  }
  .history ul {
    list-style: none;
    margin: 0.4rem 0 0;
    padding: 0;
    display: grid;
    gap: 0.3rem;
    font-size: 0.84rem;
    color: var(--color-text-muted);
  }
  .history li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.4rem;
  }
  .expander {
    border: 1px solid var(--color-border-subtle);
    border-radius: 12px;
    padding: 0.7rem 0.8rem;
  }
  .expander > summary {
    cursor: pointer;
    font-weight: 600;
  }
  .custom-form {
    margin-top: 0.75rem;
    display: grid;
    gap: 0.75rem;
  }
  .custom-form p {
    margin: 0;
  }
  .form-grid {
    display: grid;
    align-items: start;
    grid-template-columns: repeat(auto-fit, minmax(min(100%, 14rem), 1fr));
    gap: 0.75rem;
  }
  label {
    min-width: 0;
    display: grid;
    gap: 0.35rem;
    font-weight: 650;
    font-size: 0.9rem;
  }
  .scope-summary {
    min-width: 0;
    display: grid;
    align-content: start;
    gap: 0.35rem;
    font-size: 0.9rem;
  }
  .scope-summary span {
    font-weight: 650;
  }
  .scope-summary strong {
    color: var(--color-text-muted);
  }
  select,
  input {
    min-width: 0;
    border: 1px solid var(--color-border);
    border-radius: 8px;
    background: var(--color-surface);
    color: var(--color-text);
    padding: 0.55em 0.65em;
    font: inherit;
  }
  /* The value+unit pair must never overflow its grid column: both halves may
     shrink, and the unit drops to its own line when the column is too tight. */
  .expiry {
    min-width: 0;
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem;
  }
  .expiry input {
    flex: 1 1 4rem;
    min-width: 0;
  }
  .expiry select {
    flex: 0 1 auto;
    min-width: 0;
  }
  .advanced {
    display: grid;
    grid-template-columns: auto 1fr;
    align-items: start;
    gap: 0.5rem;
    padding: 0.75rem;
    border: 1px solid var(--color-warning-border);
    border-radius: 10px;
    background: var(--color-warning-soft);
  }
  .advanced input {
    margin-top: 0.2em;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem;
  }
  button {
    min-height: 2rem;
    border: 1px solid var(--color-border);
    border-radius: 8px;
    background: var(--color-surface);
    color: var(--color-text);
    padding: 0.4rem 0.75rem;
    font: inherit;
    cursor: pointer;
  }
  button.primary {
    background: var(--color-accent);
    color: var(--color-accent-contrast);
  }
  button.icon-button {
    width: 2.25rem;
    min-width: 2.25rem;
    min-height: 2.25rem;
    padding: 0;
    display: inline-grid;
    place-items: center;
  }
  button.danger {
    border-color: var(--color-danger-border);
    background: var(--color-danger-soft);
    color: var(--color-danger-text);
  }
  button:disabled {
    cursor: default;
    opacity: 0.6;
  }
  .error {
    margin: 0;
    color: var(--color-danger-text);
  }
</style>
