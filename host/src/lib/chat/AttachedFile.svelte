<script lang="ts">
  import { byteSize, type AttachedFile } from "$lib/chat/documents";

  let { file }: { file: AttachedFile } = $props();
</script>

<div>
  <strong>{file.name}</strong>
  <span>{byteSize(file.byte_length)} · The model does not see the content. Apps that work with files can use it.</span>
</div>

<style>
  div {
    display: flex;
    flex-wrap: wrap;
    gap: 0.1rem 0.6rem;
    align-items: baseline;
    flex: 1;
    min-width: 0;
    padding: 0.5rem 0.7rem;
    border: 1px solid var(--color-border-hover);
    border-radius: 12px;
    background: var(--color-surface-raised);
    color: var(--color-text);
    font-size: 0.82rem;
    overflow-wrap: anywhere;
  }
  span {
    color: var(--color-text-muted);
  }
</style>
