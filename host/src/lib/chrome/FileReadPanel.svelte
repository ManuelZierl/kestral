<script lang="ts">
  // Which registered file a read would open, as the host sees it.
  import type { FileReadFacts } from "$lib/api";
  import { sizeLabel } from "$lib/chrome/approvalSubjects";

  let { read }: { read: FileReadFacts } = $props();
  const whole = $derived(read.total_bytes !== null && read.total_bytes <= read.limit_bytes);
</script>

<section aria-label="File to be read">
  {#if read.total_bytes === null}
    <p><strong>Kestral could not check the size of this file</strong></p>
  {:else if whole}
    <p><strong>Reads the whole file ({sizeLabel(read.total_bytes)})</strong></p>
  {:else}
    <p>
      <strong>Reads the first {sizeLabel(read.limit_bytes)} of a file with {sizeLabel(read.total_bytes)}</strong>
    </p>
  {/if}
  <p>{read.relative_path ? "In folder" : "File"}: <strong>{read.resource_name}</strong></p>
  {#if read.relative_path}<p>File name: <strong>{read.relative_path}</strong></p>{/if}
</section>

<style>
  section {
    margin: 0.75rem 0;
    padding: 0.6rem 0.7rem;
    border: 1px solid var(--color-chrome-panel-border);
    border-radius: 8px;
    background: var(--color-chrome-panel-bg);
  }
  p {
    margin: 0 0 0.35rem;
    overflow-wrap: anywhere;
  }
  p:last-child {
    margin-bottom: 0;
  }
</style>
