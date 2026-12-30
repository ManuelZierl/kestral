<script lang="ts">
  import type { ChatRecallReceipt } from "$lib/api";
  import { openActivity, openAppPermissions } from "$lib/stores/navigation";

  interface Props {
    recalls: ChatRecallReceipt[];
    /** Who needs the permission: Chat, or the conversation's identity. */
    permissionHolder: string;
  }
  let { recalls, permissionHolder }: Props = $props();

  function summary({ app_name, outcome }: ChatRecallReceipt): string {
    switch (outcome.kind) {
      case "used": {
        const count = outcome.memories.length;
        if (count === 0) return `${app_name} found no related memories`;
        return `${count} ${count === 1 ? "memory" : "memories"} from ${app_name} used`;
      }
      case "skipped":
        return `${app_name} was not used: ${outcome.reason}`;
      case "not-allowed":
        return `Answered without ${app_name}: it has no permission for automatic recall here`;
      case "timed-out":
        return `Answered without ${app_name}: it did not answer in time`;
      case "failed":
        return `Answered without ${app_name}: ${outcome.reason}`;
    }
  }

  const missed = (receipt: ChatRecallReceipt) =>
    ["not-allowed", "timed-out", "failed"].includes(receipt.outcome.kind);
</script>

{#snippet run(runId: string | null)}
  {#if runId}
    <button type="button" onclick={() => openActivity(runId)}>View activity in System</button>
  {/if}
{/snippet}

<div class="recalls">
  {#each recalls as receipt (`${receipt.app_id}/${receipt.namespace}`)}
    {#if receipt.outcome.kind === "used" && receipt.outcome.memories.length > 0}
      <details>
        <summary>{summary(receipt)}</summary>
        <ul>
          {#each receipt.outcome.memories as memory}
            <li>{memory.text} <span class="source">{memory.source}</span></li>
          {/each}
        </ul>
        <p class="source">
          The model received these with your message. To correct or forget one, open {receipt.app_name}.
        </p>
        {@render run(receipt.run_id)}
      </details>
    {:else}
      <p class:missed={missed(receipt)}>
        {summary(receipt)}
        {#if receipt.outcome.kind === "not-allowed"}
          <button type="button" onclick={() => openAppPermissions(permissionHolder)}>Open Permissions</button>
        {:else if missed(receipt)}
          {@render run(receipt.run_id)}
        {/if}
      </p>
    {/if}
  {/each}
</div>

<style>
  .recalls {
    width: min(100%, 48rem);
    min-width: 0;
    margin: 0 auto 0.4rem;
    padding-inline: 1rem;
    color: var(--color-text-muted);
    font-size: 0.78rem;
    overflow-wrap: anywhere;
  }
  p {
    margin: 0;
    padding-block: 0.3rem;
  }
  .missed {
    color: var(--color-warning-text);
  }
  summary {
    width: fit-content;
    min-height: 1.75rem;
    padding-block: 0.3rem;
    cursor: pointer;
    color: var(--color-text-soft);
  }
  ul {
    display: grid;
    gap: 0.4rem;
    margin: 0.3rem 0;
    padding-inline-start: 1.1rem;
    color: var(--color-text);
  }
  .source {
    color: var(--color-text-muted);
  }
  li .source {
    display: block;
  }
  button {
    min-height: 1.5rem;
    padding: 0;
    border: 0;
    background: none;
    color: var(--color-accent-text);
    font: inherit;
    text-decoration: underline;
    cursor: pointer;
  }
</style>
