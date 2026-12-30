<script lang="ts">
  import { allowUsageOverBudget, setUsageBudget, type Billing, type UsageBudget, type UsageBudgetView } from "$lib/api";
  import { budgetText, profileName, requests } from "$lib/usage/usageModel";

  interface Props {
    profiles: { id: string; billing: Billing }[];
    budgets: UsageBudgetView[];
    changed: () => Promise<void>;
  }
  let { profiles, budgets, changed }: Props = $props();

  let editing = $state<string | null>(null);
  let amount = $state("");
  let unit = $state<UsageBudget["unit"]>("dollars");
  let period = $state<UsageBudget["period"]>("month");
  let stops = $state(true);
  let error = $state("");
  let busy = $state(false);

  // One entry for each profile, also for a deleted one that still has a budget.
  const entries = $derived([
    ...profiles,
    ...budgets.filter(({ profile }) => !profiles.some(({ id }) => id === profile)).map(({ profile }) => ({ id: profile, billing: null })),
  ].map((profile) => ({ ...profile, view: budgets.find((budget) => budget.profile === profile.id) ?? null })));

  function edit(id: string, billing: Billing | null, budget: UsageBudget | undefined) {
    editing = id;
    error = "";
    amount = budget ? String(budget.amount) : "";
    unit = budget?.unit ?? (billing === "per-use" ? "dollars" : "tokens");
    period = budget?.period ?? "month";
    stops = budget?.stops ?? true;
  }

  async function run(action: () => Promise<void>) {
    busy = true;
    error = "";
    try {
      await action();
      await changed();
      editing = null;
    } catch (cause) {
      error = String(cause);
    } finally {
      busy = false;
    }
  }

  function save(event: SubmitEvent, id: string) {
    event.preventDefault();
    const value = Number(amount);
    if (!(value > 0)) {
      error = "Enter a number greater than zero.";
      return;
    }
    void run(() => setUsageBudget(id, { amount: value, unit, period, stops }));
  }
</script>

<ul>
  {#each entries as { id, billing, view } (id)}
    <li>
      <div class="head">
        <strong>{profileName(id)}</strong>
        {#if editing !== id}
          <button type="button" aria-label={`${view ? "Change" : "Set"} budget for ${profileName(id)}`} disabled={busy} onclick={() => edit(id, billing, view?.budget)}>{view ? "Change" : "Set budget"}</button>
        {/if}
      </div>
      {#if view}
        {@const { text, level } = budgetText(view)}
        <meter min="0" max={view.budget.amount} high={view.budget.amount * 0.8} optimum="0" value={Math.min(view.used, view.budget.amount)} aria-label={`Budget used by ${profileName(id)}`}></meter>
        <p class={level} role={level === "over" ? "alert" : undefined}>{text}</p>
        {#if view.uncounted}
          <p class="quiet">{requests(view.uncounted)} {view.budget.unit === "dollars" ? "without a known price" : "without a token count"} not included.</p>
        {/if}
        {#if level === "over" && view.budget.stops && !view.allowed}
          <button type="button" disabled={busy} onclick={() => void run(() => allowUsageOverBudget(id))}>Allow more {view.budget.period === "day" ? "today" : "this month"}</button>
        {/if}
      {:else if editing !== id}
        <p class="quiet">No budget</p>
      {/if}
      {#if editing === id}
        <form onsubmit={(event) => save(event, id)} novalidate>
          <div class="fields">
            <label>Amount<input type="number" inputmode="decimal" min="0" step="any" bind:value={amount} /></label>
            <label>Unit
              <select bind:value={unit}>
                {#if billing === "per-use" || unit === "dollars"}<option value="dollars">US dollars</option>{/if}
                <option value="tokens">Tokens, sent and received</option>
              </select>
            </label>
            <label>Per
              <select bind:value={period}><option value="month">Month</option><option value="day">Day</option></select>
            </label>
          </div>
          <fieldset>
            <legend>When it is used up</legend>
            <label class="choice"><input type="radio" name={`stops-${id}`} checked={stops} onchange={() => (stops = true)} />Stop requests until I allow more</label>
            <label class="choice"><input type="radio" name={`stops-${id}`} checked={!stops} onchange={() => (stops = false)} />Only warn</label>
          </fieldset>
          <div class="actions">
            <button type="submit" class="primary" disabled={busy}>Save budget</button>
            {#if view}<button type="button" disabled={busy} onclick={() => void run(() => setUsageBudget(id, null))}>Remove budget</button>{/if}
            <button type="button" disabled={busy} onclick={() => (editing = null)}>Cancel</button>
          </div>
        </form>
      {/if}
    </li>
  {/each}
</ul>
{#if error}<p class="over" role="alert">{error}</p>{/if}

<style>
  ul { display: grid; gap: 0.6rem; margin: 0; padding: 0; list-style: none; }
  li { display: grid; gap: 0.4rem; min-width: 0; border: 1px solid var(--color-border-subtle); border-radius: 0.75rem; padding: 0.75rem; }
  .head { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 0.5rem; overflow-wrap: anywhere; }
  p { margin: 0; font-size: 0.85rem; }
  .quiet { color: var(--color-text-muted); }
  .near { color: var(--color-warning-text); }
  .over { color: var(--color-danger-text); }
  meter { width: 100%; height: 0.75rem; }
  form { display: grid; gap: 0.75rem; }
  .fields { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 10rem), 1fr)); gap: 0.7rem; }
  label { display: grid; gap: 0.3rem; min-width: 0; font-size: 0.9rem; }
  input[type="number"], select { width: 100%; min-width: 0; min-height: 2.5rem; border: 1px solid var(--color-border-strong); border-radius: 0.65rem; padding: 0.5rem 0.7rem; background: var(--color-surface-raised); color: var(--color-text); font: inherit; }
  fieldset { display: grid; gap: 0.25rem; margin: 0; padding: 0; border: 0; font-size: 0.9rem; }
  legend { padding: 0; color: var(--color-text-muted); }
  .choice { min-height: 1.75rem; display: flex; align-items: center; gap: 0.5rem; }
  .actions { display: flex; flex-wrap: wrap; gap: 0.5rem; }
  button { width: fit-content; min-height: 2.25rem; border: 1px solid var(--color-border-strong); border-radius: 0.65rem; background: var(--color-surface-raised); color: var(--color-text); padding: 0.4rem 0.8rem; font: inherit; font-size: 0.9rem; cursor: pointer; }
  button.primary { border-color: var(--color-accent); background: var(--color-accent); color: var(--color-accent-contrast); }
  button:focus-visible, input:focus-visible, select:focus-visible { outline: 2px solid var(--color-focus-ring); outline-offset: 2px; }
</style>
