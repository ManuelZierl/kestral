<script lang="ts">
  import { onMount, tick } from "svelte";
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
  import { grants, refreshGrants, requestManifestGrantAndRefresh } from "$lib/stores/grants";
  import { currentTab } from "$lib/stores/hostState";
  import { dataScopeCovers, scopeCovers } from "$lib/apps/appMetadata";
  import { listRoutines } from "$lib/routinesApi";
  import { identities, refreshIdentities } from "$lib/stores/identities";

  let profiles = $state<ConnectorConfigView[]>([]);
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

  onMount(() => {
    void load();
  });

  async function load() {
    loading = true;
    error = null;
    try {
      await Promise.all([
        refreshIdentities(),
        listConnectorConfigs().then((next) => (profiles = next)),
      ]);
    } catch (failure) {
      error = String(failure);
    } finally {
      loading = false;
    }
  }

  // Identities are installed principals, so three host reads change together.
  async function refreshPrincipals() {
    await refreshIdentities();
    await refreshApps();
    await refreshGrants(true);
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
      && !confirm(
        `Change the agent app or model of ${target.display_name}? This removes every permission it has `
        + "and asks for the new ones. Grant files and tools again afterwards.",
      )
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
      if (!confirm(`Delete ${identity.display_name}?\n${await deletionEffects(identity)}`)) return;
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
      // Trusted chrome asks about each one.
      for (const request of missingRequests(identity)) {
        await requestManifestGrantAndRefresh(identity.id, request);
      }
    } catch (failure) {
      error = String(failure);
    } finally {
      granting = null;
    }
  }

  function appName(appId: string): string {
    return $apps.find((app) => app.manifest.app_id === appId)?.manifest.display_name ?? appId;
  }

  function grantCount(appId: string): number {
    return $grants.filter((grant) => grant.holder === appId || grant.scope.provider === appId).length;
  }
</script>

<div class="identities">
  <div class="intro">
    <p>Identities are reusable assistant configurations for new conversations.</p>
    <p class="hint">A thread can be bound only while it is empty. The host keeps the active identity and its zone visible in Chat.</p>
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
        <select bind:value={draft.profile_id} required>
          <option value="" disabled>Select a profile</option>
          {#each profiles as profile}
            <option value={profile.id}>{profile.id} · {profile.default_model}</option>
          {/each}
        </select>
      </label>
      <label>
        Skills <span class="hint">(comma-separated)</span>
        <input bind:value={draft.skills} placeholder="research, writing" />
      </label>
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
            <span class:cloud={identity.zone === "cloud"} class="zone-badge">{identity.zone}</span>
          </div>
          {#if !agentApps.some((app) => app.manifest.app_id === identity.agent_app_id)}
            <p class="error" role="status">Cannot run: its agent app is turned off or not installed.</p>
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
            <summary>Inspect grants ({grantCount(identity.id)})</summary>
            <div class="grant-list">
              {#each $grants.filter((grant) => grant.holder === identity.id || grant.scope.provider === identity.id) as grant}
                <div><strong>{grant.scope.kind}</strong> · {grant.condition} · {grant.status}</div>
              {:else}
                <p class="hint">No grants currently visible for this identity.</p>
              {/each}
            </div>
          </details>
          <div class="actions">
            <button type="button" aria-label={`Edit identity ${identity.display_name}`} onclick={() => edit(identity)}>Edit</button>
            <button type="button" class="danger-button" onclick={() => void remove(identity)}>Delete identity</button>
          </div>
        </article>
      {/each}
    {/if}
  </section>
</div>

<style>
  .identities, .form-grid, .list { display: grid; gap: 0.9rem; min-width: 0; }
  .intro p, .hint, .identity-heading p, .skills { margin: 0; color: var(--color-text-muted); font-size: 0.88rem; }
  .create-card, .identity-card { display: grid; gap: 0.85rem; padding: 1rem; border: 1px solid var(--color-border); border-radius: 0.75rem; background: var(--color-surface-raised); }
  h3, h4 { margin: 0; color: var(--color-text); }
  h4 { font-size: 1rem; }
  .form-grid { grid-template-columns: repeat(auto-fit, minmax(min(100%, 14rem), 1fr)); }
  label { display: grid; gap: 0.35rem; color: var(--color-text); font-size: 0.86rem; font-weight: 650; }
  .wide { grid-column: 1 / -1; }
  input, select, textarea { box-sizing: border-box; width: 100%; border: 1px solid var(--color-border-strong); border-radius: 0.45rem; background: var(--color-surface-raised); color: var(--color-text); padding: 0.55rem 0.65rem; font: inherit; }
  textarea { resize: vertical; }
  button { border: 1px solid var(--color-border); border-radius: 0.45rem; background: var(--color-surface); color: var(--color-text); padding: 0.55rem 0.75rem; font: inherit; cursor: pointer; }
  button:focus-visible, input:focus-visible, select:focus-visible, textarea:focus-visible { outline: 2px solid var(--color-focus-ring); outline-offset: 2px; }
  .actions { display: flex; flex-wrap: wrap; align-items: center; gap: 0.5rem 0.75rem; }
  h3, h4, .identity-heading p { overflow-wrap: anywhere; }
  .primary { justify-self: start; border-color: var(--color-accent); background: var(--color-accent); color: var(--color-accent-contrast); }
  .danger-button { justify-self: start; color: var(--color-danger-text); }
  .identity-heading { display: flex; flex-wrap: wrap; align-items: start; justify-content: space-between; gap: 0.75rem; }
  .zone-badge { border: 1px solid var(--color-success-border); border-radius: 999px; background: var(--color-success-soft); color: var(--color-success-text); padding: 0.18rem 0.55rem; font-size: 0.72rem; font-weight: 700; text-transform: uppercase; }
  .zone-badge.cloud { border-color: var(--color-warning-border); background: var(--color-warning-soft); color: var(--color-warning-text); }
  details { border-top: 1px solid var(--color-border-subtle); padding-top: 0.7rem; }
  summary { cursor: pointer; color: var(--color-accent-text); font-size: 0.88rem; }
  .grant-list { display: grid; gap: 0.3rem; padding-top: 0.6rem; color: var(--color-text-muted); font-size: 0.82rem; }
  .error { margin: 0; color: var(--color-danger-text); }
  @media (max-width: 42em) { .form-grid { grid-template-columns: 1fr; } .wide { grid-column: auto; } }
</style>
