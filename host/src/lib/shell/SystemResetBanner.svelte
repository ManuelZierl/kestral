<script lang="ts">
  import { onMount } from "svelte";

  import { cancelSystemReset, dismissSystemResetNotice } from "$lib/api";
  import { isRemoteTransport, listenHostStateScope } from "$lib/hostTransport";
  import { hostInitialized } from "$lib/stores/hostState";
  import { refreshSystemReset, systemReset } from "$lib/stores/systemReset";

  let busy = $state(false);
  let error = $state<string | null>(null);

  async function act(action: () => Promise<void>) {
    busy = true;
    error = null;
    try {
      await action();
      await refreshSystemReset();
    } catch (reason) {
      error = String(reason);
    } finally {
      busy = false;
    }
  }

  onMount(() => {
    // Another window can schedule or cancel the reset.
    const unlisten = listenHostStateScope("system-reset", () => {
      if ($hostInitialized) void refreshSystemReset().catch((reason) => (error = String(reason)));
    });
    return () => void unlisten.then((stop) => stop());
  });
</script>

{#if $systemReset.pending_since}
  <div class="banner pending" role="alert">
    <p>
      <strong>Reset pending.</strong> Everything in this profile will be permanently deleted the next
      time {isRemoteTransport() ? "the Kestral backend" : "Kestral"} starts.
    </p>
    <button type="button" disabled={busy} onclick={() => void act(cancelSystemReset)}>
      Cancel reset
    </button>
  </div>
{:else if $systemReset.completed_at}
  <div class="banner completed" role="status">
    <p>
      <strong>System reset finished.</strong> This profile was returned to a fresh installation.
    </p>
    <button type="button" disabled={busy} onclick={() => void act(dismissSystemResetNotice)}>
      Dismiss
    </button>
  </div>
{/if}
{#if error}<p class="failure" role="alert">{error}</p>{/if}

<style>
  .banner {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem 1rem;
    padding: 0.6rem 1rem;
    border-bottom: 1px solid var(--color-border);
  }
  .pending {
    background: var(--color-danger-soft);
    color: var(--color-danger-text);
    border-color: var(--color-danger-border);
  }
  .completed {
    background: var(--color-surface);
    color: var(--color-text);
  }
  p {
    margin: 0;
    min-width: 0;
  }
  button {
    border: 1px solid currentColor;
    border-radius: 0.375rem;
    background: var(--color-surface);
    color: var(--color-text);
    padding: 0.375rem 0.75rem;
    font: inherit;
  }
  .failure {
    margin: 0;
    padding: 0.25rem 1rem;
    color: var(--color-danger-text);
  }
</style>
