<script lang="ts">
  import { onMount } from "svelte";
  import { SvelteSet } from "svelte/reactivity";
  import { listFileResources, type FileResourceView } from "$lib/api";
  import { actionLabel } from "$lib/system/actionLabel";
  import { dataScopeCovers, scopeCovers } from "$lib/apps/appMetadata";
  import { apps } from "$lib/stores/apps";
  import { artifacts } from "$lib/stores/artifacts";
  import { grants } from "$lib/stores/grants";
  import { openActivity, openArtifact } from "$lib/stores/navigation";
  import { approvalsAnswered, routineReview } from "$lib/stores/routineReview";
  import { capabilityLabel } from "$lib/system/capabilityLabel";
  import { listenHostStateScope } from "$lib/hostTransport";
  import {
    createRoutine,
    deleteRoutine,
    listIdentities,
    listRoutineApprovals,
    listRoutines,
    setRoutinePaused,
    testRoutine,
    updateRoutine,
    type PendingRoutineApproval,
    type Routine,
    type RoutineIdentity,
    type RoutineSpec,
  } from "$lib/routinesApi";
  import { confirmAction } from "$lib/confirmAction";
  import NotificationPanel from "./NotificationPanel.svelte";
  import { describeNotice, NOTICE_EVENTS } from "./notices";
  import RoutineForm from "./RoutineForm.svelte";
  import { budgetFreesAt, describeBudget, describeTrigger, localTime } from "./schedule";

  let routines = $state<Routine[]>([]);
  let identities = $state<RoutineIdentity[]>([]);
  let pending = $state<PendingRoutineApproval[]>([]);
  let resources = $state<FileResourceView[]>([]);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let notice = $state<string | null>(null);
  // null: no form; "new" or the edited routine.
  let showNotifications = $state(false);
  let form = $state<"new" | Routine | null>(null);
  let now = $state(Date.now());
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
        pending = (await listRoutineApprovals()) ?? [];
        now = Date.now();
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

  // A load already running may have read the list before the change, so another
  // one follows it.
  const reload = () => void (loadingInFlight ?? Promise.resolve()).then(load);

  // An answer given in trusted chrome shows at once.
  onMount(() => approvalsAnswered.subscribe((count) => {
    if (count) reload();
  }));

  // So does a change made in another browser of this host.
  onMount(() => {
    const listening = listenHostStateScope("routines", reload);
    return () => void listening.then((stop) => stop());
  });

  onMount(() => {
    void load();
    void listFileResources().then((next) => (resources = next ?? []), () => {});
    poller = setInterval(() => void load(), 5000);
    return () => {
      if (poller !== null) clearInterval(poller);
    };
  });

  async function save(spec: RoutineSpec) {
    const edited = form === "new" ? null : form;
    if (edited) await updateRoutine(edited.id, spec);
    else await createRoutine(spec);
    form = null;
    notice = edited ? "Routine saved." : "Routine created.";
    await load();
  }

  async function act(routine: Routine, action: () => Promise<void>) {
    if (actionBusy.has(routine.id)) return;
    actionBusy.add(routine.id);
    error = null;
    try {
      await action();
      await load();
    } catch (failure) {
      error = String(failure);
    } finally {
      actionBusy.delete(routine.id);
    }
  }

  const pause = (routine: Routine) => act(routine, () => setRoutinePaused(routine.id, !routine.paused));

  // A test run lasts as long as its action; the poll shows how it went.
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
    void load();
  }

  async function remove(routine: Routine) {
    if (!(await confirmAction(`Delete the routine ${routine.spec.name} and its history? A run still waiting is cancelled.`))) return;
    void act(routine, async () => {
      await deleteRoutine(routine.id);
      if (form !== "new" && form?.id === routine.id) form = null;
      notice = `Deleted ${routine.spec.name}.`;
    });
  }

  function holderName(routine: Routine): string {
    const id = routine.spec.identity_id;
    return id ? identities.find((identity) => identity.id === id)?.display_name ?? "a deleted identity" : "Routines";
  }

  function appName(id: string | null): string {
    return $apps.find((app) => app.manifest.app_id === id)?.manifest.display_name ?? id ?? "";
  }

  function resourceName(id: string): string {
    return resources.find((resource) => resource.resource_id === id)?.display_name ?? id;
  }

  function permitted(routine: Routine): boolean {
    return $grants.some((grant) =>
      grant.holder === (routine.spec.identity_id ?? "routines")
      && grant.status === "active"
      && scopeCovers({ kind: "exact-capability", ...routine.spec.capability }, grant.scope)
      && dataScopeCovers(routine.spec.data_scope, grant.data_scope));
  }

  function schedule(routine: Routine): string {
    const when = describeTrigger(routine.spec.trigger, resourceName);
    if (routine.paused || !routine.next_at) return when;
    return Date.parse(routine.next_at) <= now
      ? `${when}, waiting for the current run`
      : `${when}, next at ${localTime(routine.next_at)}`;
  }

  // The newest entry that says how a run went.
  function lastResult(routine: Routine) {
    return routine.history.find((entry) =>
      entry.run_id && !["Triggered", "Test started"].includes(entry.message));
  }
</script>

<section class="routines">
  <header class="header">
    <p class="intro">Run a permitted action on a schedule or when something changes. Every run is recorded.</p>
    <button type="button" aria-expanded={showNotifications} onclick={() => (showNotifications = !showNotifications)}>Notifications</button>
    <button class="primary" type="button" onclick={() => (form = form ? null : "new")}>
      {form ? "Close" : "Create routine"}
    </button>
  </header>

  {#if notice}<p class="notice" role="status">{notice}</p>{/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}

  {#if showNotifications}<NotificationPanel />{/if}

  {#if pending.length > 0}
    <section class="card inbox" aria-labelledby="inbox-heading">
      <h3 id="inbox-heading">Waiting for your approval ({pending.length})</h3>
      <ul>
        {#each pending as request (request.run_id)}
          <li>
            <span><strong>{request.routine_name}</strong> asks for: {actionLabel(request.capability, { apps: $apps, identities: [] })}. Expires {localTime(request.expires_at)}.</span>
            <button type="button" onclick={() => routineReview.set(request.run_id)}>Review…</button>
          </li>
        {/each}
      </ul>
    </section>
  {/if}

  {#if form}
    {#key form === "new" ? "new" : form.id}
      <RoutineForm {identities} routine={form === "new" ? null : form} {save} cancel={() => (form = null)} />
    {/key}
  {/if}

  {#if loading}<p>Loading routines…</p>
  {:else if routines.length === 0}<div class="card empty"><h3>No routines yet</h3><p>Create one to repeat an action without starting it yourself.</p></div>
  {:else}
    <div class="routine-list">
      {#each routines as routine (routine.id)}
        {@const last = lastResult(routine)}
        {@const freesAt = budgetFreesAt(routine, now)}
        <article class="card routine" class:paused={routine.paused}>
          <div class="routine-heading">
            <h3>{routine.spec.name}</h3>
            <strong>{routine.paused ? "Paused" : "Active"}</strong>
          </div>
          <p class="schedule">{schedule(routine)}</p>
          <p class="muted">{actionLabel(routine.spec.capability, { apps: $apps, identities: [] })}, as {holderName(routine)}. {describeBudget(routine.spec.budget)}.</p>
          {#if routine.spec.notify}
            <p class="muted">Notifies you when it {NOTICE_EVENTS.filter(([event]) => routine.spec.notify!.events.includes(event)).map(([, label]) => label).join(", ")}.</p>
          {/if}
          {#if routine.notices?.[0]?.state.kind === "not-sent"}
            <p class="missing">The last notification was not sent. {routine.notices[0].state.reason}</p>
          {/if}
          {#if routine.pause_reason}<p class="muted">Reason: {routine.pause_reason}</p>{/if}
          {#if freesAt !== null}<p class="muted">The run limit is used up. A slot is free at {localTime(freesAt)}.</p>{/if}
          {#if !permitted(routine)}
            <p class="missing" role="status">
              {holderName(routine)} may not use this yet. Edit the routine to grant it.
            </p>
          {/if}
          {#if last}
            <div class="result">
              <p class="excerpt" title={last.message}><span class="muted">{localTime(last.at)}</span> {last.message}</p>
              <p class="links">
                <button type="button" class="link" onclick={() => openActivity(last.run_id!)}>View run</button>
                {#each $artifacts.filter((artifact) => artifact.provenance.run_id === last.run_id) as artifact (artifact.artifact_id)}
                  <button type="button" class="link" onclick={() => openArtifact(artifact.artifact_id)}>Open {artifact.title}</button>
                {/each}
              </p>
            </div>
          {/if}
          <div class="actions">
            <button type="button" disabled={actionBusy.has(routine.id) || (routine.paused && freesAt !== null)} onclick={() => void pause(routine)}>
              {actionBusy.has(routine.id) ? "Working…" : routine.paused ? "Resume" : "Pause"}
            </button>
            <button type="button" disabled={routine.paused || actionBusy.has(routine.id)} onclick={() => void test(routine)}>Test now</button>
            <button type="button" disabled={actionBusy.has(routine.id)} onclick={() => (form = routine)}>Edit</button>
            <button type="button" class="danger" disabled={actionBusy.has(routine.id)} onclick={() => remove(routine)}>Delete</button>
          </div>
          <details>
            <summary>Inputs</summary>
            <p class="muted">{capabilityLabel(routine.spec.capability)}</p>
            <pre>{JSON.stringify(routine.spec.input, null, 2)}</pre>
          </details>
          <details>
            <summary>History ({routine.history.length})</summary>
            <ul>
              {#each routine.history as entry (entry)}
                <li><time datetime={entry.at}>{localTime(entry.at)}</time> — {entry.message}</li>
              {/each}
            </ul>
          </details>
          {#if routine.notices?.length}
            <details>
              <summary>Notifications ({routine.notices.length})</summary>
              <ul>
                {#each routine.notices as entry (`${entry.id} ${entry.app}`)}
                  <li><time datetime={entry.at}>{localTime(entry.at)}</time> — {describeNotice(entry, appName(entry.app))}</li>
                {/each}
              </ul>
            </details>
          {/if}
        </article>
      {/each}
    </div>
  {/if}
</section>

<style>
  .routines { box-sizing: border-box; display: grid; grid-template-columns: minmax(0, 1fr); align-content: start; gap: 1rem; max-width: 62rem; margin: 0 auto; width: 100%; padding: 1rem; }
  .card { background: var(--color-surface); border: 1px solid var(--color-border); border-radius: 0.9rem; padding: 1rem; }
  .header { display: flex; justify-content: space-between; gap: 1rem; align-items: center; flex-wrap: wrap; }
  h3, p { margin: 0; } h3 { font-size: 1.05rem; }
  .intro, .muted { color: var(--color-text-muted); } .intro { flex: 1 1 16rem; line-height: 1.5; }
  .routine-list, .routine { display: grid; grid-template-columns: minmax(0, 1fr); gap: .6rem; }
  .routine-list { gap: .85rem; }
  h3, .routine p, li { overflow-wrap: anywhere; }
  .schedule { font-weight: 600; }
  .excerpt { display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 3; line-clamp: 3; overflow: hidden; }
  .result { border-left: 3px solid var(--color-border-strong); padding-left: .6rem; }
  .missing { border: 1px solid var(--color-warning-border); border-radius: .5rem; padding: .5rem .7rem; background: var(--color-warning-soft); color: var(--color-warning-text); }
  button { border: 1px solid var(--color-border-strong); border-radius: .45rem; padding: .55rem .8rem; background: var(--color-surface-raised); color: var(--color-text); font: inherit; cursor: pointer; }
  button:disabled { cursor: default; opacity: .6; }
  button.primary { background: var(--color-accent); border-color: var(--color-accent); color: var(--color-accent-contrast); }
  button.danger { color: var(--color-danger-text); }
  button.link { border: none; background: transparent; color: var(--color-accent-text); padding: 0; min-height: 1.5rem; text-decoration: underline; }
  .links { display: flex; flex-wrap: wrap; gap: .25rem 1rem; }
  .error { color: var(--color-danger-text); } .notice { color: var(--color-success-text); }
  .routine-heading, .actions { display: flex; gap: .75rem; align-items: center; flex-wrap: wrap; }
  .routine-heading { justify-content: space-between; }
  .inbox ul { list-style: none; margin: .6rem 0 0; padding: 0; display: grid; gap: .5rem; }
  .inbox li { display: flex; flex-wrap: wrap; justify-content: space-between; align-items: center; gap: .5rem; }
  .paused { border-color: var(--color-warning-border); }
  pre { margin: 0; max-height: 10rem; overflow: auto; white-space: pre-wrap; font-size: .8rem; } details { border-top: 1px solid var(--color-border-subtle); padding-top: .7rem; } li { margin-top: .35rem; }
  @media (max-width: 40em) { .header > button, .actions button { flex: 1 1 9rem; } }
</style>
