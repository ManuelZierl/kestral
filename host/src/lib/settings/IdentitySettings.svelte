<script lang="ts">
  import { onMount, tick } from "svelte";
  import { get } from "svelte/store";
  import {
    createIdentity,
    deleteIdentity,
    listChatThreads,
    listConnectorConfigs,
    updateIdentity,
    type ConnectorConfigView,
    type Identity,
  } from "$lib/api";
  import { apps, refreshApps } from "$lib/stores/apps";
  import { grants, grantsRevision, refreshGrants, requestAppGrantsAndRefresh } from "$lib/stores/grants";
  import { currentTab } from "$lib/stores/hostState";
  import { openAppPermissions } from "$lib/stores/navigation";
  import { dataScopeCovers, scopeCovers } from "$lib/apps/appMetadata";
  import { listRoutines } from "$lib/routinesApi";
  import GrantTable from "$lib/grants/GrantTable.svelte";
  import ModelAccessBadge from "$lib/identities/ModelAccessBadge.svelte";
  import { connectorModelAccess, modelAccessCopy, modelZoneMoved } from "$lib/identities/modelAccess";
  import { identities, refreshIdentities } from "$lib/stores/identities";
  import { confirmAction } from "$lib/confirmAction";

  let profiles = $state<ConnectorConfigView[]>([]);
  let profilesKnown = $state(false);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let formError = $state<string | null>(null);
  let saving = $state(false);
  let granting = $state<string | null>(null);
  let editing = $state<Identity | null>(null);
  let nameInput = $state<HTMLInputElement | null>(null);
  const emptyDraft = { display_name: "", agent_app_id: "", profile_id: "", instructions: "", skills: "" };
  let draft = $state({ ...emptyDraft });

  const agentApps = $derived(
    $apps.filter((app) => app.manifest.capabilities.some((cap) => cap.name === "agent.run")),
  );

  const draftProfile = $derived(profiles.find((profile) => profile.id === draft.profile_id) ?? null);

  onMount(() => {
    void load();
    // Granting, revoking or expiry changes which models an identity reaches.
    const shown = get(grantsRevision);
    return grantsRevision.subscribe((revision) => {
      if (revision !== shown) void refreshIdentities().catch((failure) => (error = String(failure)));
    });
  });

  // Identities are installed principals, so three host reads change together.
  async function refreshPrincipals() {
    await refreshIdentities();
    await refreshApps();
    await refreshGrants(true);
  }

  async function load() {
    loading = true;
    error = null;
    try {
      await Promise.all([
        refreshIdentities(),
        listConnectorConfigs().then((next) => {
          profiles = next;
          profilesKnown = true;
        }),
      ]);
    } catch (failure) {
      error = String(failure);
    } finally {
      loading = false;
    }
  }

  function edit(identity: Identity) {
    editing = identity;
    formError = null;
    draft = {
      display_name: identity.display_name,
      agent_app_id: identity.agent_app_id,
      profile_id: identity.profile_id,
      instructions: identity.instructions,
      skills: identity.skills.join(", "),
    };
    void tick().then(() => nameInput?.focus());
  }

  function stopEditing() {
    editing = null;
    formError = null;
    draft = { ...emptyDraft };
  }

  async function submit() {
    if (saving) return;
    if (!draft.display_name.trim()) {
      formError = "Enter a name for the identity.";
      return;
    }
    if (!draft.agent_app_id || !draft.profile_id) {
      formError = "Choose an agent app and a model.";
      return;
    }
    const target = editing;
    if (
      target
      && (target.agent_app_id !== draft.agent_app_id || target.profile_id !== draft.profile_id)
      && !(await confirmAction(
        `Change the agent app or model of ${target.display_name}? This removes every permission it has `
        + "and asks for the new ones. Grant files and tools again afterwards.",
      ))
    ) return;
    saving = true;
    formError = null;
    const request = {
      display_name: draft.display_name.trim(),
      agent_app_id: draft.agent_app_id,
      profile_id: draft.profile_id,
      instructions: draft.instructions,
      skills: draft.skills.split(",").map((skill) => skill.trim()).filter(Boolean),
    };
    try {
      if (target) await updateIdentity(target.id, request);
      else await createIdentity(request);
      stopEditing();
      await refreshPrincipals();
    } catch (failure) {
      formError = String(failure);
    } finally {
      saving = false;
    }
  }

  // Say what stops working before anything is deleted.
  async function deletionEffects(identity: Identity): Promise<string> {
    const [threads, routines] = await Promise.all([listChatThreads(), listRoutines()]);
    const chats = threads.filter((thread) => thread.identity_id === identity.id).map((thread) => thread.title);
    const scheduled = routines
      .filter((routine) => routine.spec.identity_id === identity.id)
      .map((routine) => routine.spec.name);
    return [
      "Its permissions are revoked.",
      chats.length ? `These chats stay readable but can no longer send: ${chats.join(", ")}.` : "",
      scheduled.length ? `These routines will be paused: ${scheduled.join(", ")}.` : "",
    ].filter(Boolean).join("\n");
  }

  async function remove(identity: Identity) {
    error = null;
    try {
      if (!(await confirmAction(`Delete ${identity.display_name}?\n${await deletionEffects(identity)}`))) return;
      await deleteIdentity(identity.id);
      if (editing?.id === identity.id) stopEditing();
      await refreshPrincipals();
    } catch (failure) {
      error = String(failure);
    }
  }

  // The requests of an identity's own principal that no active grant covers.
  // Its permission to release its own summaries is not needed to run.
  function missingRequests(identity: Identity) {
    const manifest = $apps.find((app) => app.manifest.app_id === identity.id)?.manifest;
    return (manifest?.grant_requests ?? []).filter((request) =>
      request.scope.provider !== identity.id
      && !$grants.some((grant) =>
        grant.holder === identity.id
        && grant.status === "active"
        && scopeCovers(request.scope, grant.scope)
        && dataScopeCovers(request.data_scope, grant.data_scope)));
  }

  async function grantMissing(identity: Identity) {
    granting = identity.id;
    error = null;
    try {
      // One checklist for everything still missing.
      await requestAppGrantsAndRefresh(identity.id);
    } catch (failure) {
      error = String(failure);
    } finally {
      granting = null;
    }
  }

  function appName(appId: string): string {
    return $apps.find((app) => app.manifest.app_id === appId)?.manifest.display_name ?? appId;
  }

  function activeGrants(holder: string): number {
    return $grants.filter((grant) => grant.holder === holder && grant.status === "active").length;
  }

  function callers(provider: string): number {
    return $grants.filter((grant) =>
      grant.scope.provider === provider && grant.holder !== provider && grant.status === "active").length;
  }
</script>

<div class="identities">
  <div class="intro">
    <p>
      An identity is a named assistant with its own model, instructions and permissions. It is not a
      Kestral profile, which separates whole workspaces, or a model profile, which only chooses a model.
    </p>
    <p>Choose an identity in Chat before the first message. Chat then shows its name and whether it can use cloud models.</p>
  </div>

  {#if error}<p class="error" role="alert">{error}</p>{/if}

  {#if !loading && agentApps.length === 0}
    <div class="create-card">
      <h3>Install an agent app</h3>
      <p class="hint">An identity needs an app that provides an agent. Turn one on or install one first.</p>
      <button type="button" class="primary" onclick={() => currentTab.set("apps")}>Open Apps</button>
    </div>
  {:else}
  <form class="create-card" novalidate onsubmit={(event) => { event.preventDefault(); void submit(); }}>
    <h3>{editing ? `Edit ${editing.display_name}` : "Create identity"}</h3>
    <div class="form-grid">
      <label>
        Display name
        <input bind:this={nameInput} bind:value={draft.display_name} required maxlength="40" />
      </label>
      <label>
        Agent app
        <select bind:value={draft.agent_app_id} required>
          <option value="" disabled>Select an installed agent app</option>
          {#each agentApps as app}
            <option value={app.manifest.app_id}>{app.manifest.display_name}</option>
          {/each}
        </select>
      </label>
      <label>
        Model connector
        <select bind:value={draft.profile_id} required aria-describedby="identity-model-access">
          <option value="" disabled>Select a profile</option>
          {#each profiles as profile}
            <option value={profile.id}>{profile.id} · {profile.default_model}</option>
          {/each}
        </select>
      </label>
      <label>
        <span>Skills <span class="hint">(comma-separated)</span></span>
        <input bind:value={draft.skills} placeholder="research, writing" />
      </label>
      <div class="wide access" id="identity-model-access">
        {#if draftProfile}
          {@const access = connectorModelAccess(draftProfile)}
          <ModelAccessBadge {access} />
          <p class="hint">{modelAccessCopy[access].detail}</p>
        {/if}
      </div>
      <label class="wide">
        Instructions
        <textarea bind:value={draft.instructions} rows="4" maxlength="8000"></textarea>
      </label>
    </div>
    {#if formError}<p class="error" role="alert">{formError}</p>{/if}
    <div class="actions">
      <button class="primary" type="submit" disabled={saving}>
        {#if editing}{saving ? "Saving…" : "Save changes"}{:else}{saving ? "Creating…" : "Create identity"}{/if}
      </button>
      {#if editing}<button type="button" onclick={stopEditing} disabled={saving}>Cancel</button>{/if}
    </div>
  </form>
  {/if}

  <section class="list" aria-labelledby="identities-heading">
    <h3 id="identities-heading">Your identities</h3>
    {#if loading}
      <p class="hint">Loading identities…</p>
    {:else if $identities.length === 0}
      <p class="hint">No identities yet.</p>
    {:else}
      {#each $identities as identity (identity.id)}
        <article class="identity-card">
          <div class="identity-heading">
            <div>
              <h4>{identity.display_name}</h4>
              <p>{appName(identity.agent_app_id)} · {identity.profile_id}</p>
            </div>
            <ModelAccessBadge access={identity.model_access} />
          </div>
          <p class="hint">{modelAccessCopy[identity.model_access].detail}</p>
          {#if modelZoneMoved(identity)}
            <p class="error" role="status">
              The model connector moved between local and cloud after you created this identity. Kestral refuses new
              messages with it. Delete it and create a new one.
            </p>
          {/if}
          {#if !agentApps.some((app) => app.manifest.app_id === identity.agent_app_id)}
            <p class="error" role="status">Cannot run: its agent app is turned off or not installed.</p>
          {:else if profilesKnown && !profiles.some((profile) => profile.id === identity.profile_id)}
            <p class="error" role="status">
              Cannot run: its model connector {identity.profile_id} was deleted. Edit the identity and choose another one.
            </p>
          {:else if missingRequests(identity).length > 0}
            <div class="actions" role="status">
              <p class="error">Cannot run: permission missing.</p>
              <button type="button" disabled={granting !== null} onclick={() => void grantMissing(identity)}>
                Grant permission…
              </button>
            </div>
          {/if}
          {#if identity.instructions}<p class="instructions">{identity.instructions}</p>{/if}
          {#if identity.skills.length}<p class="skills">Skills: {identity.skills.join(", ")}</p>{/if}
          <details>
            <summary>Permissions ({activeGrants(identity.id)} active)</summary>
            <GrantTable holder={identity.id} />
            {#if callers(identity.id) > 0}
              <h5>Who may ask this identity</h5>
              <GrantTable provider={identity.id} />
            {/if}
          </details>
          <p class="hint identity-id">Identity ID <code>{identity.id}</code></p>
          <div class="actions">
            <button
              type="button"
              aria-label={`Manage permissions for ${identity.display_name}`}
              onclick={() => openAppPermissions(identity.id)}
            >Manage permissions</button>
            <button type="button" aria-label={`Edit identity ${identity.display_name}`} onclick={() => edit(identity)}>Edit</button>
            <button
              type="button"
              class="danger-button"
              aria-label={`Delete identity ${identity.display_name}`}
              onclick={() => void remove(identity)}
            >Delete identity</button>
          </div>
        </article>
      {/each}
    {/if}
  </section>
</div>

<style>
  .identities, .form-grid, .list { display: grid; gap: 0.9rem; min-width: 0; }
  /* The permissions table scrolls inside its card instead of widening it. */
  .identities, .list, .identity-card { grid-template-columns: minmax(0, 1fr); }
  .intro p, .hint, .identity-heading p, .skills { margin: 0; color: var(--color-text-muted); font-size: 0.88rem; }
  .create-card, .identity-card { display: grid; gap: 0.85rem; padding: 1rem; border: 1px solid var(--color-border); border-radius: 0.75rem; background: var(--color-surface-raised); }
  h3, h4 { margin: 0; color: var(--color-text); }
  h4 { font-size: 1rem; }
  .form-grid { grid-template-columns: repeat(auto-fit, minmax(min(100%, 14rem), 1fr)); }
  label { display: grid; gap: 0.35rem; color: var(--color-text); font-size: 0.86rem; font-weight: 650; }
  .wide { grid-column: 1 / -1; }
  input, select, textarea { box-sizing: border-box; width: 100%; border: 1px solid var(--color-border-strong); border-radius: 0.45rem; background: var(--color-surface-raised); color: var(--color-text); padding: 0.55rem 0.65rem; font: inherit; font-weight: 400; }
  textarea { resize: vertical; }
  button { border: 1px solid var(--color-border); border-radius: 0.45rem; background: var(--color-surface); color: var(--color-text); padding: 0.55rem 0.75rem; font: inherit; cursor: pointer; }
  button:focus-visible, input:focus-visible, select:focus-visible, textarea:focus-visible { outline: 2px solid var(--color-focus-ring); outline-offset: 2px; }
  .actions { display: flex; flex-wrap: wrap; align-items: center; gap: 0.5rem 0.75rem; }
  h3, h4, .identity-heading p { overflow-wrap: anywhere; }
  .primary { justify-self: start; border-color: var(--color-accent); background: var(--color-accent); color: var(--color-accent-contrast); }
  .danger-button { justify-self: start; color: var(--color-danger-text); }
  .identity-heading { display: flex; flex-wrap: wrap; align-items: start; justify-content: space-between; gap: 0.75rem; }
  .identity-heading > div { min-width: 0; }
  .identity-heading h4, .identity-heading p, .instructions, .skills, .identity-id { overflow-wrap: anywhere; }
  .access, .actions { display: flex; flex-wrap: wrap; align-items: center; gap: 0.5rem 0.75rem; }
  .access:empty { display: none; }
  .instructions { margin: 0; white-space: pre-wrap; }
  h5 { margin: 0.9rem 0 0.3rem; color: var(--color-text); font-size: 0.86rem; }
  details { border-top: 1px solid var(--color-border-subtle); padding-top: 0.7rem; }
  summary { cursor: pointer; color: var(--color-accent-text); font-size: 0.88rem; }
  .error { margin: 0; color: var(--color-danger-text); }
  @media (max-width: 42em) { .form-grid { grid-template-columns: 1fr; } .wide { grid-column: auto; } }
</style>
