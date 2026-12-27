<script lang="ts">
  // The input exactly as the action would receive it. A cut preview says so,
  // and the owner can ask for the rest before answering.
  interface Props {
    text: string;
    truncated?: boolean;
    /** A summary above already describes it, so it can stay folded. */
    summarised: boolean;
    /** Reads the complete input; `null` once the request is settled. */
    loadAll?: () => Promise<string | null>;
  }

  let { text, truncated = false, summarised, loadAll }: Props = $props();

  let complete = $state<string | null>(null);
  let loading = $state(false);
  let error = $state<string | null>(null);
  const cut = $derived(truncated && complete === null);

  async function showAll() {
    if (!loadAll || loading) return;
    loading = true;
    error = null;
    try {
      complete = await loadAll();
      if (complete === null) error = "This request is no longer waiting.";
    } catch (failure) {
      error = `Could not read the complete input. ${String(failure)}`;
    } finally {
      loading = false;
    }
  }
</script>

{#snippet body()}
  <pre>{complete ?? text}</pre>
  {#if cut}
    <p class="warning">
      This input is larger than the approval preview. Only its first 4 KB are shown.
    </p>
    {#if loadAll}
      <button type="button" disabled={loading} onclick={() => void showAll()}>
        {loading ? "Loading…" : "Show complete input"}
      </button>
    {/if}
  {/if}
  {#if error}<p class="warning" role="alert">{error}</p>{/if}
{/snippet}

{#if summarised}
  <details>
    <summary>Exact input as JSON{cut ? " (first 4 KB)" : ""}</summary>
    {@render body()}
  </details>
{:else}
  <section aria-label={cut ? "Action input preview" : "Exact action input"}>
    <strong>{cut ? "Action input preview (first 4 KB)" : "Exact action input"}</strong>
    {@render body()}
  </section>
{/if}

<style>
  section {
    margin: 0.75rem 0;
    padding: 0.6rem 0.7rem;
    border: 1px solid var(--color-chrome-panel-border);
    border-radius: 8px;
    background: var(--color-chrome-panel-bg);
  }
  summary {
    cursor: pointer;
    min-height: 1.5rem;
  }
  pre {
    max-height: 12rem;
    margin: 0.4rem 0 0;
    overflow: auto;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    color: var(--color-chrome-text);
    font-size: 0.78rem;
  }
  .warning {
    margin: 0.5rem 0 0;
    color: var(--color-chrome-accent);
    font-weight: 700;
    font-size: 0.85rem;
  }
  button {
    margin-top: 0.5rem;
    padding: 0.35rem 0.7rem;
    border: 1px solid var(--color-chrome-panel-border);
    border-radius: 8px;
    background: transparent;
    color: var(--color-chrome-text);
    font: inherit;
    cursor: pointer;
  }
</style>
