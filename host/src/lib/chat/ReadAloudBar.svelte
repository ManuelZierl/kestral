<script lang="ts">
  import { readFrom, setSpeechRate, SPEECH_RATES, speechRate, stopReading, togglePause, type Reading } from "$lib/stores/readAloud";

  let { reading }: { reading: Reading } = $props();
  const active = $derived(reading.phase === "playing" || reading.phase === "loading");
  const position = $derived(`Part ${reading.index + 1} of ${reading.count}`);
</script>

<section class="read-aloud" aria-label="Reading aloud">
  {#if reading.count}
    <button type="button" onclick={togglePause}>
      {active ? "Pause" : reading.phase === "failed" ? "Try again" : "Play"}
    </button>
  {/if}
  <button type="button" onclick={stopReading}>Stop</button>
  {#if reading.count > 1}
    <input
      type="range" min="0" max={reading.count - 1} value={reading.index}
      aria-label="Position in the message" aria-valuetext={position}
      onchange={(event) => readFrom(event.currentTarget.valueAsNumber)}
    />
  {/if}
  {#if reading.count}
    <span class="position">{position}{reading.phase === "loading" ? ", preparing…" : ""}</span>
    <select aria-label="Reading speed" value={$speechRate} onchange={(event) => setSpeechRate(Number(event.currentTarget.value))}>
      {#each SPEECH_RATES as rate}<option value={rate}>{rate}×</option>{/each}
    </select>
  {/if}
  {#if reading.error}
    <p role="alert">{reading.error}</p>
  {:else if reading.without}
    <p>{reading.without} left out.</p>
  {/if}
</section>

<style>
  .read-aloud {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.5rem;
    padding: 0.5rem 0.65rem;
    border: 1px solid var(--color-border);
    border-radius: 0.75rem;
    background: var(--color-surface);
    font-size: 0.85rem;
  }
  button,
  select {
    min-height: 2rem;
    border: 1px solid var(--color-border-strong);
    border-radius: 0.5rem;
    background: var(--color-surface);
    color: var(--color-text);
    font: inherit;
  }
  button {
    padding: 0 0.7rem;
    cursor: pointer;
  }
  button:hover {
    background: var(--color-surface-muted);
  }
  select {
    width: auto;
    padding: 0 0.25rem;
  }
  input {
    flex: 1 1 4rem;
    min-width: 0;
    height: 1.5rem;
    accent-color: var(--color-accent);
  }
  .position {
    color: var(--color-text-muted);
    font-variant-numeric: tabular-nums;
  }
  p {
    flex-basis: 100%;
    margin: 0;
    color: var(--color-text-muted);
    overflow-wrap: anywhere;
  }
  p[role="alert"] {
    color: var(--color-danger-text);
  }
</style>
