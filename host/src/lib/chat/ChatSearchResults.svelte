<script lang="ts">
  import { searchChats, type ChatSearchIdentity, type ChatSearchMatch, type ChatSearchPage } from "$lib/api";
  import { latestRequest } from "$lib/chat/latestRead";
  import { chatThreads } from "$lib/stores/chatThreads";
  import { identities } from "$lib/stores/identities";

  let { query, onOpen }: { query: string; onOpen: (match: ChatSearchMatch) => void } = $props();

  const TYPING_PAUSE_MS = 200;
  const DAY_MS = 24 * 60 * 60 * 1000;
  const IDENTITY = "identity:";

  let period = $state("any");
  let firstDay = $state("");
  let lastDay = $state("");
  let actingAs = $state("any");
  let matches = $state<ChatSearchMatch[]>([]);
  let next = $state<ChatSearchPage["next"]>(null);
  let status = $state<"searching" | "loading more" | "done">("searching");
  let error = $state<string | null>(null);
  const request = latestRequest();

  const threads = $derived(new Map($chatThreads.map((thread) => [thread.id, thread])));
  // A chat deleted since the search is gone from its results too.
  const shown = $derived(matches.filter((match) => threads.has(match.thread_id)));

  /** Midnight at the start of a chosen day, in the reader's time zone. */
  function midnight(day: string, daysLater = 0): string | null {
    if (!day) return null;
    const [year, month, date] = day.split("-").map(Number);
    return new Date(year, month - 1, date + daysLater).toISOString();
  }

  function time(): { from: string | null; until: string | null } {
    if (period === "dates") return { from: midnight(firstDay), until: midnight(lastDay, 1) };
    return { from: period === "any" ? null : new Date(Date.now() - Number(period) * DAY_MS).toISOString(), until: null };
  }

  function identity(): ChatSearchIdentity {
    if (actingAs === "any" || actingAs === "none") return { kind: actingAs };
    return { kind: "only", identity_id: actingAs.slice(IDENTITY.length) };
  }

  async function search(after: ChatSearchPage["next"]) {
    const current = request.begin();
    status = after ? "loading more" : "searching";
    error = null;
    try {
      const page = await searchChats({ query, ...time(), identity: identity(), after });
      if (!current()) return;
      matches = after ? [...matches, ...page.matches] : page.matches;
      next = page.next;
    } catch (failure) {
      if (!current()) return;
      if (!after) matches = [];
      error = String(failure);
    }
    status = "done";
  }

  $effect(() => {
    void [query, period, firstDay, lastDay, actingAs];
    status = "searching";
    const timer = setTimeout(() => void search(null), TYPING_PAUSE_MS);
    return () => {
      clearTimeout(timer);
      request.invalidate();
    };
  });

  /** The snippet is stored text, so the signs of its formatting are left out. */
  function readable(text: string): string {
    return text.replace(/\*\*|`+|\|/g, "").replace(/(^|\n)\s*(?:#{1,6}|>)\s/g, "$1").replace(/\s+/g, " ");
  }

  const dateFormat = new Intl.DateTimeFormat(undefined, { dateStyle: "medium" });
</script>

<section class="results" aria-labelledby="chat-search-messages">
  <h3 id="chat-search-messages">Messages</h3>
  <div class="filters">
    <select bind:value={period} aria-label="Time">
      <option value="any">Any time</option>
      <option value="7">Past 7 days</option>
      <option value="30">Past 30 days</option>
      <option value="365">Past year</option>
      <option value="dates">Choose dates…</option>
    </select>
    {#if $identities.length > 0}
      <select bind:value={actingAs} aria-label="Identity">
        <option value="any">All identities</option>
        <option value="none">Chat</option>
        {#each $identities as identity (identity.id)}
          <option value={IDENTITY + identity.id}>{identity.display_name}</option>
        {/each}
      </select>
    {/if}
    {#if period === "dates"}
      <label>From <input type="date" bind:value={firstDay} max={lastDay || undefined} /></label>
      <label>To <input type="date" bind:value={lastDay} min={firstDay || undefined} /></label>
    {/if}
  </div>
  {#if error}
    <p class="note" role="alert">{error}</p>
    <button type="button" class="more" onclick={() => void search(null)}>Try again</button>
  {:else}
    <p class="note" class:sr-only={shown.length > 0} role="status">
      {#if status === "searching"}
        Searching…
      {:else if shown.length === 0}
        No message matches.
      {:else}
        {shown.length}{next ? " or more" : ""} {shown.length === 1 && !next ? "message" : "messages"} found
      {/if}
    </p>
  {/if}
  <ul aria-busy={status === "searching"}>
    {#each shown as match (match.position.message_id)}
      <li>
        <button type="button" class="match" onclick={() => onOpen(match)}>
          <span class="title">{threads.get(match.thread_id)?.title}</span>
          <span class="snippet">
            {#each match.snippet as part}{#if part.matched}<mark>{part.text}</mark>{:else}{readable(part.text)}{/if}{/each}
          </span>
          <span class="meta">
            {match.role === "user" ? "You" : "Reply"} · {dateFormat.format(new Date(match.position.created_at))}
          </span>
        </button>
      </li>
    {/each}
  </ul>
  {#if next && status !== "searching"}
    <button type="button" class="more" disabled={status === "loading more"} onclick={() => void search(next)}>
      {status === "loading more" ? "Loading…" : "Show more"}
    </button>
  {/if}
</section>

<style>
  .results {
    display: grid;
    gap: 0.35rem;
    min-width: 0;
  }
  h3 {
    margin: 0.6rem 0.6rem 0;
    font-size: 0.72rem;
    font-weight: 700;
    color: var(--color-text-muted);
  }
  .filters {
    display: flex;
    flex-wrap: wrap;
    gap: 0.35rem;
  }
  .filters select,
  .filters input {
    min-width: 0;
    min-height: 2rem;
    border: 1px solid var(--color-border-strong);
    border-radius: 8px;
    padding: 0.2rem 0.4rem;
    background: var(--color-surface-raised);
    color: var(--color-text);
    font: inherit;
    font-size: 0.8rem;
  }
  .filters select {
    flex: 1 1 7rem;
  }
  .filters label {
    flex: 1 1 100%;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
    padding-left: 0.6rem;
    font-size: 0.8rem;
    color: var(--color-text-muted);
  }
  .note {
    margin: 0.25rem 0.6rem;
    font-size: 0.78rem;
    color: var(--color-text-muted);
  }
  .sr-only {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 0.15rem;
  }
  /* Results of the previous words, until the new ones are there. */
  ul[aria-busy="true"] {
    opacity: 0.6;
  }
  li {
    min-width: 0;
  }
  .match {
    width: 100%;
    display: grid;
    gap: 0.15rem;
    padding: 0.55rem 0.7rem;
    border: none;
    border-radius: 10px;
    background: transparent;
    color: var(--color-text);
    text-align: left;
    cursor: pointer;
  }
  .match:hover {
    background: var(--color-surface-hover);
  }
  .title {
    font-size: 0.84rem;
    font-weight: 500;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .snippet {
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 3;
    line-clamp: 3;
    overflow: hidden;
    overflow-wrap: anywhere;
    font-size: 0.8rem;
    line-height: 1.4;
    color: var(--color-text-muted);
  }
  mark {
    background: var(--color-warning-soft);
    color: var(--color-text);
    font-weight: 600;
  }
  .meta {
    font-size: 0.72rem;
    color: var(--color-text-faint);
  }
  .more {
    justify-self: start;
    min-height: 2rem;
    margin-left: 0.6rem;
    padding: 0.2rem 0.7rem;
    border: 1px solid var(--color-border-strong);
    border-radius: 8px;
    background: var(--color-surface-raised);
    color: var(--color-text);
    font: inherit;
    font-size: 0.8rem;
    cursor: pointer;
  }
</style>
