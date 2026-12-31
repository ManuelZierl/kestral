<script lang="ts">
  import { getArtifactFile } from "$lib/api";
  import { byteSize } from "$lib/chat/documents";
  import { isImageFile } from "$lib/chat/images";
  import { bytesOf, download, previewKind, type CreatedFile, type CreatedFiles } from "$lib/stuff/createdFiles";

  const PREVIEW_CHARACTERS = 20_000;
  interface Props {
    created: CreatedFiles;
    openArtifact?: () => void;
    /** Puts a picture into the message being written. */
    attach?: (file: File) => void;
  }
  let { created, openArtifact, attach }: Props = $props();
  let errors = $state<Record<string, string>>({});
  let texts = $state<Record<string, string>>({});
  let attempt = $state(0);

  const content = async (file: CreatedFile) => (await getArtifactFile(created.artifactId, file.sha256)).content_base64;

  async function image(file: CreatedFile, _attempt: number): Promise<string> {
    return `data:${file.mime_type};base64,${await content(file)}`;
  }

  async function run(file: CreatedFile, action: () => Promise<void>) {
    delete errors[file.name];
    try {
      await action();
    } catch (error) {
      errors[file.name] = String(error).replace(/^Error: /, "");
    }
  }

  const save = (file: CreatedFile) =>
    // The type would let a browser open the file inside this page.
    run(file, async () => download(file.name, bytesOf(await content(file)), "application/octet-stream"));

  const attachPicture = (file: CreatedFile) =>
    run(file, async () => attach?.(new File([bytesOf(await content(file))], file.name, { type: file.mime_type })));

  function togglePreview(file: CreatedFile) {
    if (file.name in texts) return void delete texts[file.name];
    void run(file, async () => {
      const text = new TextDecoder().decode(bytesOf(await content(file)));
      texts[file.name] = text.length > PREVIEW_CHARACTERS ? `${text.slice(0, PREVIEW_CHARACTERS)}\n…` : text;
    });
  }
</script>

<section aria-label="Created files">
  {#each created.files as file (file.name)}
    <article>
      {#if previewKind(file) === "image"}
        {#await image(file, attempt)}
          <p class="note" role="status">Loading {file.name}…</p>
        {:then source}
          <img src={source} alt={file.name} />
        {:catch error}
          <p role="alert">
            {file.name}: {String(error).replace(/^Error: /, "")}
            <button type="button" onclick={() => attempt++}>Retry</button>
          </p>
        {/await}
      {/if}
      <div class="file">
        <span><strong>{file.name}</strong> <small>{byteSize(file.size_bytes)}</small></span>
        {#if previewKind(file) === "text"}
          <button type="button" aria-expanded={file.name in texts} aria-label={`Preview ${file.name}`}
            onclick={() => togglePreview(file)}>{file.name in texts ? "Hide" : "Preview"}</button>
        {/if}
        {#if attach && isImageFile({ type: file.mime_type })}
          <button type="button" aria-label={`Attach ${file.name} to the message`} onclick={() => void attachPicture(file)}>Attach</button>
        {/if}
        <button type="button" aria-label={`Download ${file.name}`} onclick={() => void save(file)}>Download</button>
      </div>
      {#if errors[file.name]}<p role="alert">{errors[file.name]}</p>{/if}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex (a scrolled region must be reachable by keyboard) -->
      {#if file.name in texts}<pre tabindex="0">{texts[file.name]}</pre>{/if}
    </article>
  {/each}
  {#if created.record.length}
    <details>
      <summary>{created.files.length ? "How these files were made" : "How this was calculated"}</summary>
      {#each created.record as [name, text]}
        <p class="note">{name}</p>
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <pre tabindex="0">{text}</pre>
      {/each}
      {#if openArtifact}<button type="button" onclick={openArtifact}>Open in Artifacts</button>{/if}
    </details>
  {/if}
</section>

<style>
  section {
    display: grid;
    gap: 0.5rem;
    min-width: 0;
    margin-block: 0.5rem;
  }
  article {
    min-width: 0;
    overflow: hidden;
    border: 1px solid var(--color-border-subtle);
    border-radius: 12px;
    background: var(--color-surface-raised);
  }
  img {
    display: block;
    max-width: 100%;
    max-height: min(32rem, 70dvh);
    margin-inline: auto;
  }
  .file {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.4rem 0.6rem;
    padding: 0.5rem 0.7rem;
  }
  .file span {
    flex: 1 1 10rem;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  img + .file {
    border-top: 1px solid var(--color-border-subtle);
  }
  strong {
    font-size: 0.88rem;
  }
  small,
  .note {
    color: var(--color-text-muted);
    font-size: 0.8rem;
  }
  button {
    min-height: 2rem;
    padding: 0.25rem 0.75rem;
    border: 1px solid var(--color-border-hover);
    border-radius: 999px;
    background: var(--color-surface);
    color: var(--color-text);
    font: inherit;
    font-size: 0.82rem;
    cursor: pointer;
  }
  button:hover {
    background: var(--color-surface-hover);
  }
  p {
    margin: 0;
    padding: 0.4rem 0.7rem;
  }
  [role="alert"] {
    color: var(--color-danger-text);
    font-size: 0.82rem;
  }
  pre {
    max-height: 18rem;
    margin: 0;
    padding: 0.6rem 0.7rem;
    overflow: auto;
    border-top: 1px solid var(--color-border-subtle);
    font-size: 0.78rem;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  summary {
    min-height: 1.5rem;
    color: var(--color-text-soft);
    font-size: 0.82rem;
    cursor: pointer;
  }
  details .note {
    padding-inline: 0;
  }
  .note::first-letter {
    text-transform: uppercase;
  }
  details pre {
    border: 1px solid var(--color-border-subtle);
    border-radius: 8px;
  }
  details button {
    margin-top: 0.5rem;
  }
</style>
