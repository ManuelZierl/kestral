<script lang="ts">
  import { getChatImageInput, type ChatImageInput, type ChatThread } from "$lib/api";
  import { imagesOf } from "$lib/chat/documents";
  import { attachedImage } from "$lib/chat/images";
  import { removeAttachmentFromThread } from "$lib/stores/chatThreads";
  import { dismissImageUpload, imageUploads } from "$lib/stores/imageUploads";

  interface Props {
    thread: ChatThread;
    /** Changes whenever the thread may use another model. */
    modelKey: string;
    /** Set while the selected model is known not to accept images. */
    blocked: boolean;
  }
  let { thread, modelKey, blocked = $bindable() }: Props = $props();

  const images = $derived(imagesOf(thread.draft_attachments));
  const uploads = $derived($imageUploads.filter((upload) => upload.threadId === thread.id));
  let model = $state<ChatImageInput | null>(null);
  let removeError = $state("");

  const threadId = $derived(thread.id);
  const hasImages = $derived(images.length > 0);
  $effect(() => {
    void modelKey;
    model = null;
    if (!hasImages) return;
    let current = true;
    getChatImageInput(threadId).then(
      (answer) => { if (current) model = answer; },
      // The model call itself still refuses images it cannot use.
      (error) => console.error("Could not check the model for image input", error),
    );
    return () => { current = false; };
  });
  $effect(() => {
    blocked = hasImages && model?.image_input === "unsupported";
  });

  async function remove(sha256: string) {
    removeError = "";
    try {
      await removeAttachmentFromThread(thread.id, sha256);
    } catch (error) {
      removeError = `The image could not be removed. ${String(error)}`;
    }
  }
</script>

{#if images.length || uploads.length}
  <ul aria-label="Attached images">
    {#each images as image (image.sha256)}
      <li>
        {#await attachedImage(thread.id, image.sha256) then url}
          <img src={url} alt={image.name} />
        {:catch}
          <span class="unavailable">Not available</span>
        {/await}
        <button type="button" class="remove" aria-label={`Remove ${image.name}`} onclick={() => void remove(image.sha256)}>×</button>
      </li>
    {/each}
    {#each uploads as upload (upload.id)}
      <li class:failed={upload.error}>
        {#if upload.error}
          <span class="unavailable" role="alert"><strong>{upload.name}</strong> {upload.error}</span>
        {:else}
          {#if upload.dataUrl}<img class="uploading" src={upload.dataUrl} alt={upload.name} />{/if}
          <progress aria-label={`Uploading ${upload.name}`} value={upload.dataUrl ? upload.progress : undefined}></progress>
        {/if}
        <button type="button" class="remove" aria-label={`${upload.error ? "Dismiss" : "Cancel"} ${upload.name}`}
          onclick={() => dismissImageUpload(upload.id)}>×</button>
      </li>
    {/each}
  </ul>
  {#if removeError}<p role="alert">{removeError}</p>{/if}
  {#if hasImages && model?.image_input === "unsupported"}
    <p role="alert">{model.model} cannot read images. Choose another model or remove the images to send this message.</p>
  {:else if hasImages && model?.image_input === "unknown"}
    <p class="hint">Kestral does not know whether {model.model} can read images. If it cannot, the provider may refuse this message.</p>
  {/if}
{/if}

<style>
  ul {
    width: 100%;
    max-width: 46rem;
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    position: relative;
    min-width: 4.5rem;
    max-width: 9rem;
    height: 4.5rem;
    border: 1px solid var(--color-border-hover);
    border-radius: 12px;
    background: var(--color-surface-raised);
    overflow: hidden;
  }
  li.failed {
    max-width: min(100%, 24rem);
    height: auto;
    min-height: 2.25rem;
    align-self: flex-start;
    border-color: var(--color-danger-border);
  }
  img {
    display: block;
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
  .uploading {
    opacity: 0.5;
  }
  progress {
    position: absolute;
    inset: auto 0.4rem 0.4rem;
    width: calc(100% - 0.8rem);
    height: 0.4rem;
    accent-color: var(--color-accent);
  }
  .unavailable {
    display: block;
    padding: 0.5rem 2.25rem 0.5rem 0.65rem;
    font-size: 0.78rem;
    overflow-wrap: anywhere;
  }
  .remove {
    position: absolute;
    top: 0.2rem;
    right: 0.2rem;
    width: 1.75rem;
    height: 1.75rem;
    display: grid;
    place-items: center;
    padding: 0;
    border: 1px solid var(--color-border-hover);
    border-radius: 50%;
    background: var(--color-surface-raised);
    color: var(--color-text);
    font-size: 1rem;
    line-height: 1;
    cursor: pointer;
  }
  p {
    width: 100%;
    max-width: 46rem;
    margin: 0;
    color: var(--color-danger-text);
    font-size: 0.8rem;
  }
  .hint {
    color: var(--color-text-muted);
  }
</style>
