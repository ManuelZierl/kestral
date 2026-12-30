<script lang="ts">
  import { onDestroy } from "svelte";
  import { clearUsage, exportUsage, getUsage, type UsageRange, type UsageReport } from "$lib/api";
  import { apps } from "$lib/stores/apps";
  import { download } from "$lib/stuff/createdFiles";
  import UsageBudgets from "$lib/usage/UsageBudgets.svelte";
  import UsageChart from "$lib/usage/UsageChart.svelte";
  import {
    bars, BILLING, byBilling, costText, count, group, missingText, money, profileName, RANGES, requests, short, sum, tokensText,
    type Grouping,
  } from "$lib/usage/usageModel";

  const COLUMNS = ["Cost", "Requests", "Sent", "Of it cached", "Received", "Average time"];

  let range = $state<UsageRange>("month");
  let grouping = $state<Grouping>("model");
  let report = $state<UsageReport | null>(null);
  let error = $state("");
  let confirming = $state(false);
  let latest = 0;

  const rows = $derived(report?.rows ?? []);
  const groups = $derived(group(rows, grouping));
  const total = $derived(sum(rows));
  const missing = $derived(missingText(total));
  const day = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeZone: "UTC" });

  async function load() {
    const asked = ++latest;
    try {
      const next = await getUsage(range);
      if (asked === latest) {
        report = next;
        error = "";
      }
    } catch (cause) {
      if (asked === latest) error = `The usage could not be read. ${String(cause)}`;
    }
  }
  $effect(() => {
    void range;
    void load();
  });
  // Agents and routines add to it while this page is open.
  const timer = setInterval(() => { if (document.visibilityState === "visible") void load(); }, 15_000);
  onDestroy(() => clearInterval(timer));

  const appName = (id: string) => $apps.find((app) => app.manifest.app_id === id)?.manifest.display_name ?? id;

  async function save() {
    if (!report) return;
    try {
      const { from, to } = report;
      download(`kestral-usage-${from}-${to}.csv`, await exportUsage(from, to), "text/csv");
    } catch (cause) {
      error = `The usage could not be exported. ${String(cause)}`;
    }
  }

  async function clear() {
    confirming = false;
    try {
      await clearUsage();
      await load();
    } catch (cause) {
      error = `The records could not be deleted. ${String(cause)}`;
    }
  }
</script>

<div class="usage">
  <label class="range">
    <span>Time</span>
    <select bind:value={range}>
      {#each RANGES as option (option.value)}<option value={option.value}>{option.label}</option>{/each}
    </select>
  </label>
  {#if error}<p class="error" role="alert">{error}</p>{/if}

  {#if report && rows.length === 0}
    <p class="quiet">No model was used in this time.</p>
  {:else if report}
    <div class="figures">
      {#each byBilling(rows) as { billing, sums } (billing)}
        <section aria-label={BILLING[billing].title}>
          <h3>{BILLING[billing].title}</h3>
          <p class="figure">{billing === "per-use" ? costText(billing, sums) : tokensText(sums, sums.input + sums.output)}{#if billing !== "per-use"}<small>tokens</small>{/if}</p>
          <p>{requests(sums.requests)}{billing === "per-use" ? `, ${tokensText(sums, sums.input + sums.output)} tokens` : ""}</p>
          <p class="quiet">{BILLING[billing].note}</p>
        </section>
      {/each}
    </div>
    <UsageChart bars={bars(rows, report.from, report.to)} />

    <div class="table-head">
      <label>
        <span>Group by</span>
        <select bind:value={grouping}>
          <option value="model">Model</option>
          <option value="app">App or identity</option>
          <option value="day">Day</option>
        </select>
      </label>
    </div>
    <table aria-label="Usage">
      <thead>
        <tr>
          <th scope="col">{grouping === "model" ? "Model" : grouping === "app" ? "App or identity" : "Day"}</th>
          {#each COLUMNS as column (column)}<th scope="col">{column}</th>{/each}
        </tr>
      </thead>
      <tbody>
        {#each groups as { key, row, billing, sums } (key)}
          {@const values = [
            billing === null && sums.cost > 0 ? money(sums.cost) : billing === null ? (sums.without_cost ? "Unknown" : "–") : costText(billing, sums),
            `${count(sums.requests)}${sums.not_completed ? ` (${count(sums.not_completed)} not completed)` : ""}`,
            tokensText(sums, sums.input),
            tokensText(sums, sums.cache_read),
            tokensText(sums, sums.output),
            `${(sums.total_ms / sums.requests / 1000).toFixed(1)} s`,
          ]}
          <tr>
            <th scope="row">
              {#if grouping === "model"}{row.model}<small>{profileName(row.profile)}</small>
              {:else if grouping === "app"}{appName(row.app)}
              {:else}{day.format(new Date(`${row.day}T00:00:00Z`))}{/if}
            </th>
            {#each values as value, index (COLUMNS[index])}<td data-label={COLUMNS[index]}>{value}</td>{/each}
          </tr>
        {/each}
      </tbody>
    </table>
    {#if missing}<p class="quiet">{missing}</p>{/if}
  {/if}

  {#if report}
    <section class="part">
      <h3>Budgets</h3>
      <p class="quiet">Kestral checks a budget before each request, so the last request can go over it. It covers what goes through Kestral, not what you use elsewhere with the same account. Another model is never used instead.</p>
      {#if report.profiles.length || report.budgets.length}
        <UsageBudgets profiles={report.profiles} budgets={report.budgets} changed={load} />
      {:else}
        <p class="quiet">Add a model provider first.</p>
      {/if}
    </section>
    <section class="part">
      <h3>Records</h3>
      <p class="quiet">For each request Kestral keeps time, model, app, activity and these numbers on this host, but no text. An app that contacts a model by itself does not appear here.</p>
      <div class="actions">
        <button type="button" disabled={rows.length === 0} onclick={() => void save()}>Export as CSV</button>
        {#if confirming}
          <button type="button" class="danger" onclick={() => void clear()}>Delete all records</button>
          <button type="button" onclick={() => (confirming = false)}>Keep</button>
        {:else}
          <button type="button" onclick={() => (confirming = true)}>Delete records</button>
        {/if}
      </div>
      {#if confirming}<p role="alert">Budgets then count from zero. This cannot be undone.</p>{/if}
    </section>
  {/if}
</div>

<style>
  .usage { display: grid; grid-template-columns: minmax(0, 1fr); gap: 1.1rem; }
  h3, p { margin: 0; }
  h3 { font-size: 1rem; }
  .quiet { color: var(--color-text-muted); font-size: 0.85rem; }
  .error { color: var(--color-danger-text); overflow-wrap: anywhere; }
  label { display: flex; flex-wrap: wrap; align-items: center; gap: 0.5rem; width: fit-content; }
  select { min-height: 2.5rem; border: 1px solid var(--color-border-strong); border-radius: 0.65rem; padding: 0.4rem 0.7rem; background: var(--color-surface-raised); color: var(--color-text); font: inherit; }
  .figures { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 13rem), 1fr)); gap: 0.75rem; }
  .figures section { display: grid; align-content: start; gap: 0.25rem; border: 1px solid var(--color-border-subtle); border-radius: 0.75rem; padding: 0.85rem; background: var(--color-surface-raised); font-size: 0.9rem; }
  .figures h3 { font-size: 0.85rem; color: var(--color-text-muted); }
  .figure { font-size: 1.6rem; font-weight: 650; line-height: 1.2; }
  .figure small { margin-left: 0.35rem; font-size: 0.85rem; font-weight: 400; color: var(--color-text-muted); }
  table { width: 100%; border-collapse: collapse; font-size: 0.88rem; font-variant-numeric: tabular-nums; }
  th, td { padding: 0.5rem 0.6rem; border-bottom: 1px solid var(--color-border-subtle); text-align: right; vertical-align: top; }
  th:first-child { padding-left: 0; text-align: left; font-weight: 600; width: 30%; overflow-wrap: anywhere; }
  thead th { color: var(--color-text-muted); font-weight: 500; }
  th small { display: block; color: var(--color-text-muted); font-weight: 400; }
  @media (max-width: 60em) {
    table, tbody { display: grid; gap: 0.6rem; }
    thead { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
    tbody tr { display: grid; border: 1px solid var(--color-border-subtle); border-radius: 0.75rem; padding: 0.75rem; }
    tbody th, tbody td { display: flex; justify-content: space-between; gap: 1rem; width: auto; border: 0; padding: 0.15rem 0; }
    tbody th { display: block; padding-bottom: 0.4rem; }
    td::before { content: attr(data-label); color: var(--color-text-muted); }
  }
  .part { display: grid; gap: 0.6rem; border-top: 1px solid var(--color-border-subtle); padding-top: 1rem; }
  .actions { display: flex; flex-wrap: wrap; gap: 0.5rem; }
  button { width: fit-content; min-height: 2.5rem; border: 1px solid var(--color-border-strong); border-radius: 0.65rem; background: var(--color-surface-raised); color: var(--color-text); padding: 0.5rem 0.8rem; font: inherit; cursor: pointer; }
  button:disabled { cursor: default; opacity: 0.6; }
  button.danger { border-color: var(--color-danger-border); background: var(--color-danger-soft); color: var(--color-danger-text); }
  button:focus-visible, select:focus-visible { outline: 2px solid var(--color-focus-ring); outline-offset: 2px; }
</style>
