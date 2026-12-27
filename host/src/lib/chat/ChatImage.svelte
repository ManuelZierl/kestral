<script lang="ts">
  import type { ChatImage } from "$lib/api";
  import { imageUrl } from "./chatImages";

  let { image }: { image: ChatImage } = $props();
</script>

{#await imageUrl(image)}
  <span class="placeholder" role="status">Loading {image.name}</span>
{:then url}
  <img src={url} alt={image.name} />
{:catch}
  <span class="placeholder" role="status">{image.name} could not be loaded.</span>
{/await}

<style>
  img {
    display: block;
    max-width: 100%;
    max-height: inherit;
    object-fit: contain;
    border: 1px solid var(--color-border);
    border-radius: 0.5rem;
  }
  .placeholder {
    display: grid;
    place-items: center;
    min-height: 4rem;
    padding: 0.5rem;
    border: 1px dashed var(--color-border-hover);
    border-radius: 0.5rem;
    color: var(--color-text-muted);
    font-size: 0.8rem;
  }
</style>
