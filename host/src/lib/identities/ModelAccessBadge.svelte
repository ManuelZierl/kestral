<script lang="ts">
  import type { ModelAccess } from "$lib/api";
  import { modelAccessCopy } from "./modelAccess";

  let { access }: { access: ModelAccess } = $props();
  const copy = $derived(modelAccessCopy[access]);
</script>

<!-- Label and icon carry the meaning; color only supports them. -->
<span class="model-access {access}" title={copy.detail}>
  <svg viewBox="0 0 24 24" aria-hidden="true">
    {#if access === "local-only"}
      <path d="M4 5h16v11H4zM9 20h6M12 16v4" />
    {:else if access === "cloud-enabled"}
      <path d="M7 18a4 4 0 0 1-.5-7.97 5.5 5.5 0 0 1 10.6-1.1A4.6 4.6 0 0 1 16.8 18z" />
    {:else}
      <path d="M12 4a8 8 0 1 0 0 16 8 8 0 0 0 0-16zM6.5 6.5l11 11" />
    {/if}
  </svg>
  {copy.label}
</span>

<style>
  .model-access {
    display: inline-flex;
    align-items: center;
    flex: none;
    gap: 0.3em;
    max-width: 100%;
    border: 1px solid var(--color-border-strong);
    border-radius: 999px;
    background: var(--color-surface-muted);
    color: var(--color-text-muted);
    padding: 0.2em 0.6em;
    font-size: 0.75rem;
    font-weight: 700;
    line-height: 1.3;
  }
  .local-only {
    border-color: var(--color-success-border);
    background: var(--color-success-soft);
    color: var(--color-success-text);
  }
  /* A dashed edge keeps the two apart without color, also when zoomed out. */
  .cloud-enabled {
    border-color: var(--color-warning-text);
    border-style: dashed;
    background: var(--color-warning-soft);
    color: var(--color-warning-text);
  }
  svg {
    flex: none;
    width: 1.15em;
    height: 1.15em;
    fill: none;
    stroke: currentColor;
    stroke-width: 2;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
</style>
