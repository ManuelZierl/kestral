<script lang="ts">
  import type { ChatContextView, ChatThread } from "$lib/api";
  import { notSentText } from "$lib/chat/longChats";
  import { changeHistory } from "$lib/stores/chatThreads";

  interface Props {
    thread: ChatThread;
    context: ChatContextView;
    showContext: () => void;
  }
  let { thread, context, showContext }: Props = $props();

  const text = $derived(notSentText(context, thread));
  let error = $state("");

  async function summarize() {
    error = "";
    try {
      await changeHistory(thread.id, { kind: "set-mode", mode: "summary" });
    } catch (cause) {
      error = `This could not be changed. ${String(cause)}`;
    }
  }
</script>

{#if text}
  <div class="long-chat-note" role="note">
    <p>{text}</p>
    <div>
      {#if context.mode !== "summary"}
        <button type="button" onclick={() => void summarize()}>Send a summary of them</button>
      {/if}
      <button type="button" onclick={showContext}>{context.mode === "summary" && thread.history?.summary ? "Show summary" : "More options"}</button>
    </div>
    {#if error}<p role="alert">{error}</p>{/if}
  </div>
{/if}

<style>
  .long-chat-note {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: center;
    gap: 0.35rem 0.75rem;
    padding: 0.6rem 0;
    border-block: 1px solid var(--color-border-subtle);
    font-size: 0.82rem;
    color: var(--color-text-muted);
    text-align: center;
  }
  p {
    margin: 0;
  }
  p[role="alert"] {
    flex-basis: 100%;
    color: var(--color-danger-text);
  }
  div > div {
    display: flex;
    flex-wrap: wrap;
    justify-content: center;
    gap: 0.35rem 0.75rem;
  }
  button {
    min-height: 1.75rem;
    padding: 0;
    border: 0;
    background: none;
    color: var(--color-accent-text);
    font: inherit;
    text-decoration: underline;
    cursor: pointer;
  }
</style>
