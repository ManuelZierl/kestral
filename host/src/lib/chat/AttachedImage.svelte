<script lang="ts">
  import type { AttachedImage } from "$lib/chat/documents";
  import { attachedImage } from "$lib/chat/images";

  let { threadId, image }: { threadId: string; image: AttachedImage } = $props();
  let dialog = $state<HTMLDialogElement>();
  let source = $derived(attachedImage(threadId, image.sha256));
</script>

{#await source}
  <span class="frame" style:aspect-ratio={`${image.width} / ${image.height}`} role="status" aria-label={`Loading ${image.name}`}></span>
{:then url}
  <button type="button" class="frame" style:aspect-ratio={`${image.width} / ${image.height}`}
    aria-label={`Open ${image.name}`} onclick={() => dialog?.showModal()}>
    <img src={url} alt={image.name} />
  </button>
  <!-- A click beside the image lands on the dialog itself. -->
  <dialog bind:this={dialog} aria-label={image.name}
    onclick={(event) => { if (event.target === dialog) dialog?.close(); }}>
    <div class="full">
      <header>
        <span>{image.name}</span>
        <button type="button" onclick={() => dialog?.close()}>Close</button>
      </header>
      <img src={url} alt={image.name} width={image.width} height={image.height} />
    </div>
  </dialog>
{:catch error}
  <p role="alert">
    {image.name}: {String(error).replace(/^Error: /, "")}
    <button type="button" onclick={() => (source = attachedImage(threadId, image.sha256))}>Retry</button>
  </p>
{/await}

<style>
  .frame {
    display: block;
    height: min(12rem, 40dvh);
    max-width: 100%;
    padding: 0;
    overflow: hidden;
    border: 1px solid var(--color-border-subtle);
    border-radius: 12px;
    background: var(--color-surface-raised);
  }
  button {
    cursor: pointer;
  }
  .frame img {
    display: block;
    width: 100%;
    height: 100%;
    object-fit: contain;
  }
  dialog {
    max-width: calc(100vw - 2rem);
    max-height: calc(100dvh - 2rem);
    padding: 0;
    border: 1px solid var(--color-border-subtle);
    border-radius: 12px;
    background: var(--color-surface-raised);
    color: var(--color-text);
  }
  dialog::backdrop {
    background: var(--color-scrim);
  }
  .full {
    display: grid;
    gap: 0.5rem;
    padding: 0.75rem;
  }
  .full img {
    max-width: 100%;
    max-height: calc(100dvh - 8rem);
    width: auto;
    height: auto;
    margin: auto;
  }
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 1rem;
    overflow-wrap: anywhere;
  }
  header button,
  p button {
    min-height: 2rem;
    padding: 0.25rem 0.75rem;
    border: 1px solid var(--color-border-hover);
    border-radius: 999px;
    background: var(--color-surface-raised);
    color: var(--color-text);
    font: inherit;
  }
  p {
    margin: 0;
    color: var(--color-danger-text);
    font-size: 0.85rem;
  }
</style>
