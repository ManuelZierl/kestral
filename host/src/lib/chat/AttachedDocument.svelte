<script lang="ts">
  import { byteSize, documentLength, type AttachedDocument } from "$lib/chat/documents";

  let { document }: { document: AttachedDocument } = $props();
  const unread = $derived(document.unread.length + document.unread_omitted);
</script>

<details>
  <summary>
    <strong>{document.name}</strong>
    <span>{documentLength(document)} · read by {document.app_name}</span>
    {#if unread > 0}
      <span class="unread">{unread === 1 ? "1 part" : `${unread.toLocaleString()} parts`} not read</span>
    {/if}
  </summary>
  <div class="content">
    {#if unread > 0}
      <p>Not read, so the model does not know what is there:</p>
      <ul>
        {#each document.unread as gap}<li><strong>{gap.location}</strong>: {gap.reason}</li>{/each}
        {#if document.unread_omitted > 0}<li>{document.unread_omitted.toLocaleString()} more</li>{/if}
      </ul>
    {/if}
    <p>How the text begins:</p>
    {#each document.preview as passage}
      <blockquote>{passage.text}<cite>{passage.location}</cite></blockquote>
    {/each}
    <p class="source">
      {byteSize(document.byte_length)}. {document.app_name} keeps the text and Kestral the file, until you delete this chat.
    </p>
  </div>
</details>

<style>
  details {
    width: 100%;
    min-width: 0;
    border: 1px solid var(--color-border-hover);
    border-radius: 12px;
    background: var(--color-surface-raised);
    color: var(--color-text);
    font-size: 0.82rem;
    overflow-wrap: anywhere;
  }
  summary {
    display: flex;
    flex-wrap: wrap;
    gap: 0.1rem 0.6rem;
    align-items: baseline;
    padding: 0.5rem 0.7rem;
    cursor: pointer;
  }
  summary::before {
    content: "\25B8";
    color: var(--color-text-muted);
  }
  details[open] > summary::before {
    content: "\25BE";
  }
  summary::-webkit-details-marker {
    display: none;
  }
  span,
  cite,
  .source {
    color: var(--color-text-muted);
  }
  .unread {
    color: var(--color-warning-text);
  }
  .content {
    max-height: min(18rem, 45dvh);
    padding: 0 0.7rem 0.6rem;
    overflow-y: auto;
  }
  p {
    margin: 0.3rem 0;
  }
  ul {
    margin: 0.3rem 0;
    padding-inline-start: 1.1rem;
  }
  blockquote {
    margin: 0.3rem 0;
    padding-inline-start: 0.6rem;
    border-inline-start: 2px solid var(--color-border-hover);
    white-space: pre-wrap;
  }
  cite {
    display: block;
    font-style: normal;
  }
</style>
