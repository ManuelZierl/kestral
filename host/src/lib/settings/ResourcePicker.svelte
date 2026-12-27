<script lang="ts">
  // Chooses registered resources by name, so nobody has to type an id.
  interface Props {
    legend: string;
    options: { id: string; label: string }[];
    selected: string[];
    empty: string;
    disabled?: boolean;
    error?: string;
  }

  let { legend, options, selected = $bindable(), empty, disabled = false, error = "" }: Props = $props();
  const errorId = $props.id();
  // What is already chosen stays visible, so it can be unticked.
  let initial = $state<string[]>([]);
  $effect.pre(() => {
    const unknown = selected.filter((id) => !options.some((option) => option.id === id));
    if (unknown.some((id) => !initial.includes(id))) initial = [...new Set([...initial, ...unknown])];
  });
  const shown = $derived([
    ...options,
    ...initial
      .filter((id) => !options.some((option) => option.id === id))
      .map((id) => ({ id, label: "Not found" })),
  ]);
</script>

<fieldset class:invalid={Boolean(error)} aria-describedby={error ? errorId : undefined}>
  <legend>{legend}</legend>
  {#each shown as option (option.id)}
    <label>
      <input type="checkbox" value={option.id} bind:group={selected} {disabled} />
      <span>{option.label}<code>{option.id}</code></span>
    </label>
  {:else}
    <p>{empty}</p>
  {/each}
  {#if error}<p class="error" id={errorId} role="alert">{error}</p>{/if}
</fieldset>

<style>
  fieldset {
    min-width: 0;
    max-height: 14rem;
    overflow-y: auto;
    margin: 0;
    border: 1px solid var(--color-border);
    border-radius: 8px;
    padding: 0.4rem 0.65rem;
    font-size: 0.9rem;
  }
  fieldset.invalid {
    border-color: var(--color-danger-border);
  }
  legend {
    font-weight: 650;
  }
  label {
    display: flex;
    gap: 0.5rem;
    align-items: flex-start;
    min-height: 1.5rem;
    padding: 0.2rem 0;
  }
  label span {
    min-width: 0;
    display: grid;
    overflow-wrap: anywhere;
  }
  code {
    color: var(--color-text-muted);
    font-size: 0.75rem;
  }
  p {
    margin: 0.3rem 0;
    color: var(--color-text-muted);
  }
  .error {
    color: var(--color-danger-text);
  }
</style>
