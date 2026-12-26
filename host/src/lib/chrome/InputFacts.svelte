<script lang="ts">
  // What the host knows about the input of an action that waits for approval,
  // in words a person can check. The exact input is shown by ExactInput.
  import type { ApprovalFacts } from "$lib/api";
  import FileReadPanel from "$lib/chrome/FileReadPanel.svelte";
  import { sizeLabel } from "$lib/chrome/approvalSubjects";

  interface Props {
    facts: ApprovalFacts | undefined;
    providerName: string;
  }

  let { facts, providerName }: Props = $props();
</script>

{#if facts?.file_write}
  {@const write = facts.file_write}
  <section class="panel" aria-label="File to be written">
    <p class="consequence">
      {write.replaces_existing === true
        ? "Replaces an existing file"
        : write.replaces_existing === false
          ? "Creates a new file"
          : "Kestral could not check whether this file already exists. It may be replaced."}
    </p>
    <p>
      {write.relative_path ? "In folder" : "File"}:
      <strong>{write.resource_name ?? "not known to Kestral just now"}</strong>
    </p>
    {#if write.relative_path}<p>File name: <strong>{write.relative_path}</strong></p>{/if}
    <strong>New content ({sizeLabel(write.bytes)})</strong>
    {#if write.text === null}
      <p class="detail">Not readable text.</p>
    {:else}
      <pre>{write.text}</pre>
      {#if write.text_truncated}
        <p class="warning">Only the beginning of the new content is shown.</p>
      {/if}
    {/if}
  </section>
{/if}
{#if facts?.file_read}<FileReadPanel read={facts.file_read} />{/if}
{#each facts?.binary ?? [] as item}
  <p class="consequence">
    Sends {sizeLabel(item.bytes)} of {item.media_type ?? "binary data"} to {providerName}
    (<code>{item.field}</code>).
  </p>
{/each}
{#if facts?.outline}
  <section class="panel" aria-label="Input without the binary data">
    <strong>Input, with binary data shown as its size</strong>
    <pre>{facts.outline.text}</pre>
    {#if facts.outline.truncated}
      <p class="warning">Only the beginning is shown.</p>
    {/if}
  </section>
{/if}
{#if facts?.model_request}
  {@const request = facts.model_request}
  <section class="panel" aria-label="Request summary">
    {#if request.message !== null}
      <strong>Message being sent</strong>
      <pre>{request.message}{request.message_truncated ? "…" : ""}</pre>
    {/if}
    <p class="detail">
      With {request.earlier_messages} earlier message{request.earlier_messages === 1 ? "" : "s"}
      and {request.instruction_chars.toLocaleString("en-US")} characters of instructions.
    </p>
    {#if request.other_fields.length > 0}
      <p class="detail">The input also contains: {request.other_fields.join(", ")}.</p>
    {/if}
  </section>
{/if}

<style>
  .panel {
    margin: 0.75rem 0;
    padding: 0.6rem 0.7rem;
    border: 1px solid var(--color-chrome-panel-border);
    border-radius: 8px;
    background: var(--color-chrome-panel-bg);
  }
  pre {
    max-height: 12rem;
    margin: 0.4rem 0 0;
    overflow: auto;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    color: var(--color-chrome-text);
    font-size: 0.78rem;
  }
  .panel p {
    margin: 0 0 0.5rem;
  }
  strong {
    overflow-wrap: anywhere;
  }
  .consequence {
    font-weight: 600;
  }
  .detail {
    color: var(--color-chrome-text-muted);
  }
  .warning {
    margin: 0.5rem 0 0;
    color: var(--color-chrome-accent);
    font-weight: 700;
    font-size: 0.85rem;
  }
</style>
