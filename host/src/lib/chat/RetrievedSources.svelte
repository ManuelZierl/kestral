<script lang="ts">
  import type { Source, UnreadSource } from "$lib/chat/searchSources";

  let { sources, unread }: { sources: Source[]; unread: UnreadSource[] } = $props();
  const day = (value: string) => new Date(value).toLocaleDateString(undefined, { dateStyle: "medium" });
</script>

<details class="search-sources">
  <summary>Retrieved sources ({sources.length}{unread.length ? `, ${unread.length} failed` : ""})</summary>
  <ol>
    {#each sources as source (source.id)}
      <li>
        <a href={source.url} target="_blank" rel="noreferrer noopener">{source.title}</a>
        <small>
          {new URL(source.url).hostname}
          {#if source.author && source.author !== new URL(source.url).hostname}· {source.author}{/if}
          · {source.published_at ? `dated ${day(source.published_at)}` : "no date found"}
          · {source.text === undefined ? "search result only" : "page read"} · retrieved {day(source.retrieved_at)}
        </small>
        <p>{source.excerpt}</p>
        {#if source.text && source.text !== source.excerpt}
          <details>
            <summary>Text the model received</summary>
            <p class="text">{source.text}</p>
          </details>
        {/if}
      </li>
    {/each}
  </ol>
  {#if unread.length}
    <p><strong>Not available</strong></p>
    <ul>
      {#each unread as { what, reason }}<li><bdi>{what}</bdi>: {reason}</li>{/each}
    </ul>
  {/if}
</details>

<style>
  .search-sources {
    overflow-wrap: anywhere;
    margin-block: 0.75rem;
    font-size: 0.9rem;
  }
  summary {
    cursor: pointer;
    min-height: 1.5rem;
  }
  a {
    color: var(--color-text);
  }
  ol,
  ul {
    margin: 0.5rem 0;
    padding-inline-start: 1.6rem;
  }
  li {
    margin-block-end: 0.75rem;
  }
  li p {
    margin: 0.25rem 0;
    color: var(--color-text-muted);
  }
  small {
    display: block;
    color: var(--color-text-muted);
  }
  .text {
    max-height: 16rem;
    overflow-y: auto;
    white-space: pre-wrap;
  }
</style>
