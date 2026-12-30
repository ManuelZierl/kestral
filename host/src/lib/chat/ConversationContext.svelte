<script lang="ts">
  import type { ChatContextView, ChatHistoryChange, ChatThread, LongChats } from "$lib/api";
  import { about, exact, LONG_CHAT_MODES } from "$lib/chat/longChats";
  import { counted } from "$lib/plural";
  import { changeHistory } from "$lib/stores/chatThreads";
  import { openUsage } from "$lib/stores/navigation";
  import { budgetText, costText, requests, tokensText } from "$lib/usage/usageModel";

  interface Props {
    thread: ChatThread;
    context: ChatContextView;
  }
  let { thread, context }: Props = $props();

  let error = $state("");
  const used = $derived(context.other_tokens + context.history_tokens);
  const chosen = $derived(thread.history?.mode ?? "");
  const mode = $derived(LONG_CHAT_MODES.find(({ value }) => value === context.mode)!);
  const summary = $derived(thread.history?.summary ?? null);
  const pinned = $derived((thread.history?.pinned ?? []).flatMap((id) => thread.messages.find((message) => message.id === id) ?? []));
  const written = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

  async function change(next: ChatHistoryChange) {
    error = "";
    try {
      await changeHistory(thread.id, next);
    } catch (cause) {
      error = `This could not be changed. ${String(cause)}`;
    }
  }
</script>

<section class="conversation-context" aria-labelledby="conversation-context-title">
  <h4 id="conversation-context-title">Conversation</h4>
  <p>
    Your next message brings about {about(used)} tokens along{context.context_window
      ? `; ${context.model} takes ${exact(context.context_window)}`
      : ""}.
  </p>
  {#if context.context_window}
    <meter min="0" max={context.context_window} high={context.context_window - context.reply_tokens} value={used}
      aria-label="Part of the model's context in use"></meter>
  {/if}
  <dl>
    <div><dt>Earlier messages</dt><dd>{about(context.history_tokens)}</dd></div>
    <div><dt>Instructions, tools and app context</dt><dd>{about(context.other_tokens)}</dd></div>
    <div><dt>Kept free for the reply</dt><dd>{about(context.reply_tokens)}</dd></div>
  </dl>
  {#if !context.context_window}
    <p class="quiet">Kestral does not know how much {context.model || "this model"} takes. You can limit earlier messages under Settings → Chat.</p>
  {/if}
  {#if context.history}
    <p>
      Of {counted(context.messages, "message")}, the newest {context.history.sent} go along word for word{context.history.pinned.length
        ? `, and ${context.history.pinned.length} pinned`
        : ""}.
    </p>
  {/if}

  {#if context.usage.requests}
    <p>
      So far this chat used {tokensText(context.usage, context.usage.input + context.usage.output)} tokens in {requests(context.usage.requests)}{context.usage.cost > 0 ? ` and cost ${costText("per-use", context.usage).replace("At", "at")}` : ""}.
      {#if context.usage.cost === 0 && context.usage.without_cost}The price is not known.{/if}
    </p>
  {/if}
  {#if context.billing}
    <p class="quiet">{context.billing === "per-use" ? "The selected provider bills per use." : context.billing === "subscription" ? "The selected provider counts this against your subscription. It does not tell Kestral how much is left." : "The selected model runs locally."}</p>
  {/if}
  {#if context.budget}<p class="quiet">Budget: {budgetText(context.budget).text}</p>{/if}
  <button type="button" class="usage-link" onclick={openUsage}>Open Usage</button>

  <label>
    <span>When a chat gets long</span>
    <select value={chosen} onchange={(event) => void change({ kind: "set-mode", mode: (event.currentTarget.value || null) as LongChats | null })}>
      <option value="">As in Settings</option>
      {#each LONG_CHAT_MODES as option (option.value)}
        <option value={option.value}>{option.label}</option>
      {/each}
    </select>
  </label>
  <p class="quiet">{chosen ? "" : `${mode.label}. `}{mode.description}</p>
  {#if context.mode === "summary" && thread.history?.problem}
    <p role="alert">The summary could not be updated: {thread.history.problem}</p>
  {/if}

  {#if summary}
    <details>
      <summary>Summary of the first {counted(summary.messages, "message")}</summary>
      <p class="quiet">Written {summary.model ? `by ${summary.model} ` : ""}on {written.format(new Date(summary.created_at))}. It can be incomplete or wrong. Your messages are unchanged.</p>
      <pre>{summary.text}</pre>
      <button type="button" onclick={() => void change({ kind: "delete-summary" })}>Delete summary</button>
      <p class="quiet">If you keep summaries on, the next message has a new one written.</p>
    </details>
  {/if}
  {#if pinned.length}
    <h5>Pinned messages</h5>
    <ul>
      {#each pinned as message (message.id)}
        <li>
          <span>{message.text}</span>
          <button type="button" aria-label={`Unpin ${message.text.slice(0, 60)}`} onclick={() => void change({ kind: "unpin", message_id: message.id })}>Unpin</button>
        </li>
      {/each}
    </ul>
  {/if}
  {#if error}<p role="alert">{error}</p>{/if}
</section>

<style>
  .conversation-context {
    display: grid;
    gap: 0.5rem;
    margin-block: 0.5rem 1rem;
    max-width: 46rem;
    font-size: 0.85rem;
  }
  h4,
  h5,
  p,
  dl,
  dd,
  ul {
    margin: 0;
  }
  h4 {
    font-size: 0.95rem;
  }
  h5 {
    font-size: 0.85rem;
  }
  p[role="alert"] {
    color: var(--color-danger-text);
  }
  .quiet {
    color: var(--color-text-muted);
  }
  meter {
    width: 100%;
    height: 0.75rem;
  }
  dl > div {
    display: flex;
    justify-content: space-between;
    gap: 1rem;
  }
  dt {
    color: var(--color-text-muted);
  }
  dd {
    font-variant-numeric: tabular-nums;
  }
  label {
    display: grid;
    gap: 0.25rem;
    font-weight: 600;
  }
  select {
    width: 100%;
    max-width: 24rem;
    min-height: 2.25rem;
    padding: 0.3rem 0.5rem;
    border: 1px solid var(--color-border);
    border-radius: 0.5rem;
    background: var(--color-surface);
    color: var(--color-text);
    font: inherit;
    font-weight: 400;
  }
  summary {
    min-height: 1.75rem;
    cursor: pointer;
  }
  pre {
    margin: 0.5rem 0;
    padding: 0.6rem;
    border: 1px solid var(--color-border-subtle);
    border-radius: 0.5rem;
    background: var(--color-surface);
    font: inherit;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  ul {
    display: grid;
    gap: 0.4rem;
    padding: 0;
    list-style: none;
  }
  li {
    display: flex;
    align-items: start;
    justify-content: space-between;
    gap: 0.75rem;
  }
  li span {
    display: -webkit-box;
    overflow: hidden;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    overflow-wrap: anywhere;
  }
  .usage-link {
    justify-self: start;
  }
  button {
    min-height: 1.75rem;
    padding: 0.2rem 0.6rem;
    border: 1px solid var(--color-border);
    border-radius: 0.5rem;
    background: var(--color-surface);
    color: var(--color-text);
    font: inherit;
    cursor: pointer;
  }
</style>
