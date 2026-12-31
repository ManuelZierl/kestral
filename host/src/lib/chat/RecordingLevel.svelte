<script lang="ts">
  import { SOUND, watchLevel } from "./microphoneLevel";

  let { stream, words = true }: { stream: MediaStream; words?: boolean } = $props();

  // Longer than a pause between two sentences.
  const QUIET_MS = 4_000;

  let level = $state<number | null>(null);
  let sound = $state<"unknown" | "heard" | "quiet">("unknown");

  $effect(() => {
    let last = Date.now();
    level = null;
    sound = "unknown";
    return watchLevel(stream, (now) => {
      level = now;
      if (now >= SOUND) {
        last = Date.now();
        sound = "heard";
      } else if (Date.now() - last >= QUIET_MS) sound = "quiet";
    });
  });
</script>

{#if level !== null}
  <span class="bar" aria-hidden="true"><span style:inline-size="{Math.round(level * 100)}%"></span></span>
{/if}
<!-- The state in words, for anyone who cannot see the bar or has motion turned off. -->
{#if words}
  <span class="state" role="status">
    {#if sound === "heard"}Microphone hears sound
    {:else if sound === "quiet"}No sound. Check your microphone.
    {/if}
  </span>
{/if}

<style>
  .bar {
    display: inline-block;
    inline-size: 5rem;
    max-inline-size: 100%;
    block-size: 0.5rem;
    border: 1px solid var(--color-border-strong);
    border-radius: 999px;
    background: var(--color-surface);
    overflow: hidden;
  }
  .bar span {
    display: block;
    block-size: 100%;
    background: var(--color-accent);
    transition: inline-size 100ms linear;
  }
  .state:empty {
    display: none;
  }
  @media (prefers-reduced-motion: reduce) {
    .bar {
      display: none;
    }
  }
</style>
