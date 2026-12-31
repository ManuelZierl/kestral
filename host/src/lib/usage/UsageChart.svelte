<script lang="ts">
  import { requests, short, tokensText, type Bar } from "$lib/usage/usageModel";

  let { bars }: { bars: Bar[] } = $props();

  const most = $derived(Math.max(1, ...bars.map(({ tokens }) => tokens)));
  let shown = $state<number | null>(null);
  const detail = $derived(shown === null ? null : bars[shown] ?? null);
  /** Every how many bars a label fits. */
  const step = $derived(Math.ceil(bars.length / 5));
</script>

<figure>
  <figcaption>
    <strong>Tokens {bars.length > 12 || bars.length === 7 || bars.length === 1 ? "per day" : "over time"}</strong>
    <span aria-hidden="true">
      {detail ? `${detail.label}: ${tokensText(detail.sums, detail.tokens)} tokens, ${requests(detail.sums.requests)}` : `Highest: ${short(most)}`}
    </span>
  </figcaption>
  <!-- The table below holds the same numbers for screen readers and keyboards. -->
  <div class="plot" role="presentation" onpointerleave={() => (shown = null)}>
    {#each bars as bar, index (bar.label)}
      <div class="slot" role="presentation" class:shown={shown === index} onpointerenter={() => (shown = index)} onpointerdown={() => (shown = index)}>
        <div class="bar" style:height={`${(bar.tokens / most) * 100}%`} class:empty={bar.tokens === 0}></div>
      </div>
    {/each}
  </div>
  <div class="labels" aria-hidden="true">
    {#each bars as bar, index (bar.label)}
      <span>{#if (bars.length - 1 - index) % step === 0}<span>{bar.label}</span>{/if}</span>
    {/each}
  </div>
</figure>

<style>
  figure {
    margin: 0;
    display: grid;
    gap: 0.4rem;
    min-width: 0;
  }
  figcaption {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    gap: 0.25rem 1rem;
    font-size: 0.85rem;
  }
  figcaption span {
    color: var(--color-text-muted);
    font-variant-numeric: tabular-nums;
  }
  .plot {
    display: flex;
    align-items: stretch;
    gap: 2px;
    height: 9rem;
    border-bottom: 1px solid var(--color-border-strong);
  }
  .slot {
    flex: 1 1 0;
    min-width: 0;
    display: flex;
    flex-direction: column;
    justify-content: flex-end;
    align-items: center;
  }
  .slot.shown {
    background: var(--color-surface-muted);
  }
  .bar {
    width: 100%;
    max-width: 2.5rem;
    min-height: 2px;
    border-radius: 4px 4px 0 0;
    background: var(--color-accent);
  }
  .bar.empty {
    min-height: 0;
  }
  .labels {
    display: flex;
    gap: 2px;
    height: 1.1rem;
    color: var(--color-text-muted);
    font-size: 0.75rem;
  }
  .labels > span {
    position: relative;
    flex: 1 1 0;
    min-width: 0;
  }
  .labels > span > span {
    position: absolute;
    right: 50%;
    transform: translateX(50%);
    white-space: nowrap;
  }
  .labels > span:last-child > span {
    right: 0;
    transform: none;
  }
  .labels > span:only-child > span {
    right: 50%;
    transform: translateX(50%);
  }
</style>
