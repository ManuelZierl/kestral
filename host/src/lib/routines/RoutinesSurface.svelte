<script lang="ts">
  import { onMount } from "svelte";
  import { SvelteSet } from "svelte/reactivity";
  import { dataScopeLabel } from "$lib/system/dataScopeLabel";
  import { capabilityLabel } from "$lib/system/capabilityLabel";
  import type { AppDataChangeKind } from "$lib/api";
  import {
    APP_DATA_CHANGE_KINDS,
    createRoutine,
    listIdentities,
    listRoutines,
    RESOURCE_FILTER_TOPIC,
    ROUTINE_EVENT_TOPICS,
    setRoutinePaused,
    testRoutine,
    validateRoutineSpec,
    type Routine,
    type RoutineIdentity,
    type RoutineBudget,
    type RoutineSpec,
  } from "$lib/routinesApi";

  let routines = $state<Routine[]>([]);
  let identities = $state<RoutineIdentity[]>([]);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let notice = $state<string | null>(null);
  let showCreate = $state(false);
  let creating = $state(false);
  let name = $state("");
  let identityId = $state<string | null>(null);
  let provider = $state("");
  let capability = $state("");
  let inputText = $state("{}");
  let scopeKind = $state<"none" | "resources">("none");
  let resourceIdsText = $state("");
  let triggerKind = $state<"interval" | "cron" | "event">("interval");
  let intervalSeconds = $state(3600);
  let cronExpression = $state("0 * * * *");
  let eventTopic = $state<string>(RESOURCE_FILTER_TOPIC);
  let eventResource = $state("");
  let eventChangeKinds = $state<AppDataChangeKind[]>([]);
  let approvalTtl = $state(300);
  let formError = $state<string | null>(null);

  let budget = $state<RoutineBudget>({
    max_runs: 100,
    window_seconds: 86400,
    max_concurrent: 1,
    max_children: 0,
    max_failures: 5,
  });
  let loadingInFlight: Promise<void> | null = null;
  let poller: ReturnType<typeof setInterval> | null = null;
  // A plain Set inside $state is not reactive; buttons would stay "Working…".
  const actionBusy = new SvelteSet<string>();

  async function load() {
    if (loadingInFlight) return loadingInFlight;
    loadingInFlight = (async () => {
      try {
      routines = await listRoutines();
      identities = await listIdentities();
      error = null;
      } catch (failure) {
        error = String(failure);
      } finally {
        loading = false;
        loadingInFlight = null;
      }
    })();
    return loadingInFlight;
  }

  onMount(() => {
    void load();
    poller = setInterval(() => void load(), 5000);
    return () => {
      if (poller !== null) clearInterval(poller);
    };
  });

  function parsedInput(): Record<string, unknown> | null {
    try {
      const value: unknown = JSON.parse(inputText);
      return value !== null && typeof value === "object" && !Array.isArray(value)
        ? value as Record<string, unknown>
        : null;
    } catch {
      return null;
    }
  }

  async function submit() {
    const input = parsedInput();
    if (!input) {
      formError = "Inputs must be a JSON object.";
      return;
    }
    const spec: RoutineSpec = {
      name,
      identity_id: identityId,
      capability: { provider, capability },
      input: input as RoutineSpec["input"],
      data_scope: scopeKind === "none"
        ? { kind: "none" }
        : { kind: "resources", resource_ids: resourceIdsText.split(",").map((id) => id.trim()).filter(Boolean) },
      trigger: triggerKind === "interval"
        ? { kind: "interval", seconds: intervalSeconds }
        : triggerKind === "cron"
          ? { kind: "cron", expression: cronExpression }
          : {
            kind: "event",
            topic: eventTopic,
            resource_ref: eventTopic === RESOURCE_FILTER_TOPIC && eventResource.trim() ? eventResource.trim() : null,
            change_kinds: eventTopic === RESOURCE_FILTER_TOPIC && eventChangeKinds.length > 0 ? eventChangeKinds : null,
          },
      budget,
      approval_ttl_seconds: approvalTtl,
    };
    formError = validateRoutineSpec(spec);
    if (formError) return;
    creating = true;
    try {
      await createRoutine(spec);
      showCreate = false;
      name = "";
      notice = "Routine created.";
      await load();
    } catch (failure) {
      formError = String(failure);
    } finally {
      creating = false;
    }
  }

  async function pause(routine: Routine) {
    if (actionBusy.has(routine.id)) return;
    actionBusy.add(routine.id);
    try {
      await setRoutinePaused(routine.id, !routine.paused);
      await load();
    } catch (failure) {
      error = String(failure);
    } finally {
      actionBusy.delete(routine.id);
    }
  }

  async function test(routine: Routine) {
    if (routine.paused || actionBusy.has(routine.id)) return;
    actionBusy.add(routine.id);
    try {
      await testRoutine(routine.id);
      notice = `Test requested for ${routine.spec.name}.`;
    } catch (failure) {
      error = String(failure);
    } finally {
      actionBusy.delete(routine.id);
    }
  }
</script>

<section class="routines">
  <header class="header">
    <div>
      <p class="eyebrow">Bundled app · routines</p>
      <h2>Routines</h2>
      <p class="intro">Run an approved capability on a schedule or event. Every run remains attributable and visible.</p>
    </div>
    <button class="primary" type="button" onclick={() => (showCreate = !showCreate)}>
      {showCreate ? "Close" : "Create routine"}
    </button>
  </header>

  {#if notice}<p class="notice" role="status">{notice}</p>{/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}

  {#if showCreate}
    <form class="card form" onsubmit={(event) => { event.preventDefault(); void submit(); }}>
      <h3>New routine</h3>
      <label>Name <input bind:value={name} placeholder="Morning summary" /></label>
      <label>Run as
        <select
          value={identityId ?? ""}
          onchange={(event) => {
            const value = (event.currentTarget as HTMLSelectElement).value;
            identityId = value || null;
          }}
        >
          <option value="">Dedicated routines app (ordinary grants)</option>
          {#each identities as identity (identity.id)}
            <option value={identity.id}>{identity.display_name} ({identity.zone})</option>
          {/each}
        </select>
      </label>
      <div class="two-col">
        <label>Capability provider <input bind:value={provider} placeholder="notes" /></label>
        <label>Capability name <input bind:value={capability} placeholder="list_notes" /></label>
      </div>
      <label>Exact inputs (JSON object)
        <textarea bind:value={inputText} rows="4" spellcheck="false"></textarea>
      </label>
      <label>Data scope
        <select bind:value={scopeKind}><option value="none">No registered resource</option><option value="resources">Exact resources</option></select>
      </label>
      {#if scopeKind === "resources"}
        <label>Exact resource IDs (comma-separated)
          <input bind:value={resourceIdsText} placeholder="resource-123, resource-456" />
        </label>
      {/if}
      <div class="two-col">
        <label>Trigger
          <select bind:value={triggerKind}>
            <option value="interval">Interval</option><option value="cron">UTC cron</option><option value="event">Event</option>
          </select>
        </label>
        {#if triggerKind === "interval"}
          <label>Seconds <input type="number" min="1" step="1" bind:value={intervalSeconds} /></label>
        {:else if triggerKind === "cron"}
          <label>Five UTC fields <input bind:value={cronExpression} placeholder="0 * * * *" /></label>
        {:else}
          <label>Topic
            <select bind:value={eventTopic}>
              {#each ROUTINE_EVENT_TOPICS as topic (topic)}<option value={topic}>{topic}</option>{/each}
            </select>
          </label>
        {/if}
      </div>
      {#if triggerKind === "event" && eventTopic === RESOURCE_FILTER_TOPIC}
        <label>Resource reference (optional) <input bind:value={eventResource} /></label>
        <fieldset>
          <legend>Change kinds (none selected: any change, including deletions)</legend>
          <div class="kinds">
            {#each APP_DATA_CHANGE_KINDS as kind (kind)}
              <label class="kind"><input type="checkbox" value={kind} bind:group={eventChangeKinds} /> {kind}</label>
            {/each}
          </div>
        </fieldset>
      {/if}
      <fieldset>
        <legend>Run budget</legend>
        <div class="budget-grid">
          <label>Max runs <input type="number" min="1" max="1000" step="1" bind:value={budget.max_runs} /></label>
          <label>Window seconds <input type="number" min="1" max="604800" step="1" bind:value={budget.window_seconds} /></label>
          <label>Max concurrent <input type="number" min="1" max="8" step="1" bind:value={budget.max_concurrent} /></label>
          <label>Max children <input type="number" min="0" max="100" step="1" bind:value={budget.max_children} /></label>
          <label>Max failures <input type="number" min="1" max="100" step="1" bind:value={budget.max_failures} /></label>
        </div>
      </fieldset>
      <label>Approval expiry (seconds) <input type="number" min="1" step="1" bind:value={approvalTtl} /></label>
      {#if formError}<p class="error" role="alert">{formError}</p>{/if}
      <button class="primary" type="submit" disabled={creating}>{creating ? "Creating…" : "Create routine"}</button>
    </form>
  {/if}

  {#if loading}<p>Loading routines…</p>
  {:else if routines.length === 0}<div class="card empty"><h3>No routines yet</h3><p>Create one to automate a recurring capability invocation.</p></div>
  {:else}
    <div class="routine-list">
      {#each routines as routine (routine.id)}
        <article class="card routine" class:paused={routine.paused}>
          <div class="routine-heading"><div><h3>{routine.spec.name}</h3><p class="muted">{capabilityLabel(routine.spec.capability)}</p></div><strong>{routine.paused ? "Paused" : "Active"}</strong></div>
          <dl><div><dt>Target</dt><dd><code>{capabilityLabel(routine.spec.capability)}</code></dd></div><div><dt>Inputs</dt><dd><pre>{JSON.stringify(routine.spec.input, null, 2)}</pre></dd></div><div><dt>Scope</dt><dd>{dataScopeLabel(routine.spec.data_scope)}</dd></div></dl>
          {#if routine.pause_reason}<p class="muted">Reason: {routine.pause_reason}</p>{/if}
          <div class="actions">
            <button type="button" disabled={actionBusy.has(routine.id)} onclick={() => void pause(routine)}>
              {actionBusy.has(routine.id) ? "Working…" : routine.paused ? "Resume" : "Pause"}
            </button>
            <button type="button" disabled={routine.paused || actionBusy.has(routine.id)} onclick={() => void test(routine)}>Test now</button>
          </div>
          <details><summary>History ({routine.history.length})</summary><ul>{#each routine.history as entry (entry.at)}<li><time datetime={entry.at}>{entry.at}</time> — {entry.message}</li>{/each}</ul></details>
        </article>
      {/each}
    </div>
  {/if}
</section>

<style>
  .routines { display: grid; gap: 1rem; max-width: 62rem; margin: 0 auto; width: 100%; }
  .header, .card { background: var(--color-surface); border: 1px solid var(--color-border); border-radius: 0.9rem; padding: 1rem; }
  .header { display: flex; justify-content: space-between; gap: 1rem; align-items: flex-start; flex-wrap: wrap; }
  h2, h3, p { margin: 0; } h2 { margin-top: .15rem; } h3 { font-size: 1.05rem; }
  .eyebrow { color: var(--color-accent); font-size: .75rem; font-weight: 700; text-transform: uppercase; letter-spacing: .08em; }
  .intro, .muted, dt { color: var(--color-text-muted); } .intro { margin-top: .4rem; line-height: 1.5; }
  .form, .routine-list { display: grid; gap: .85rem; } label { display: grid; gap: .3rem; font-weight: 600; }
  input, textarea, select { width: 100%; border: 1px solid var(--color-border-strong); border-radius: .45rem; padding: .55rem; background: var(--color-surface-raised); color: var(--color-text); font: inherit; }
  .kinds { display: flex; flex-wrap: wrap; gap: .4rem 1rem; }
  .kind { display: flex; align-items: center; gap: .4rem; font-weight: 400; }
  .kind input { width: auto; }
  .two-col { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 14rem), 1fr)); gap: .75rem; }
  button { border: 1px solid var(--color-border-strong); border-radius: .45rem; padding: .55rem .8rem; background: var(--color-surface-raised); color: var(--color-text); font: inherit; }
  button.primary { background: var(--color-accent); border-color: var(--color-accent); color: var(--color-accent-contrast); }
  .error { color: var(--color-danger-text); } .notice { color: var(--color-success-text); }
  .routine-heading, .actions { display: flex; justify-content: space-between; gap: .75rem; align-items: center; flex-wrap: wrap; }
  .paused { border-color: var(--color-warning-border); } dl { display: grid; gap: .55rem; margin: .8rem 0; } dt { font-size: .78rem; } dd { margin: .15rem 0 0; }
  pre { margin: 0; max-height: 10rem; overflow: auto; white-space: pre-wrap; font-size: .8rem; } details { border-top: 1px solid var(--color-border-subtle); padding-top: .7rem; } li { margin-top: .35rem; }
  @media (max-width: 40em) { .header > button, .actions button { flex: 1 1 9rem; } }
</style>
