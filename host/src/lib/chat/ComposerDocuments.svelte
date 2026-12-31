<script lang="ts">
  import type { ChatThread } from "$lib/api";
  import AttachedDocument from "$lib/chat/AttachedDocument.svelte";
  import AttachedFile from "$lib/chat/AttachedFile.svelte";
  import { documentsOf, filesOf } from "$lib/chat/documents";
  import { removeAttachmentFromThread } from "$lib/stores/chatThreads";
  import { dismissDocumentUpload, documentUploads, type DocumentUpload } from "$lib/stores/documentUploads";
  import { currentTab } from "$lib/stores/hostState";
  import { openAppPermissions } from "$lib/stores/navigation";

  interface Props {
    thread: ChatThread;
    /** Who needs the permission: Chat, or the conversation's identity. */
    permissionHolder: string;
  }
  let { thread, permissionHolder }: Props = $props();

  const documents = $derived(documentsOf(thread.draft_attachments));
  const files = $derived(filesOf(thread.draft_attachments));
  const uploads = $derived($documentUploads.filter((upload) => upload.threadId === thread.id));
  let removeError = $state("");

  function status({ uploaded, reading }: DocumentUpload): string {
    if (uploaded < 1) return `Uploading, ${Math.floor(uploaded * 100)}%`;
    if (!reading?.total) return "Reading…";
    return `Reading, ${reading.done.toLocaleString()} of ${reading.total.toLocaleString()} ${reading.unit}`;
  }

  function share({ uploaded, reading }: DocumentUpload): number | undefined {
    if (uploaded < 1) return uploaded;
    return reading?.total ? reading.done / reading.total : undefined;
  }

  async function remove(sha256: string) {
    removeError = "";
    try {
      await removeAttachmentFromThread(thread.id, sha256);
    } catch (error) {
      removeError = `The document could not be removed. ${String(error)}`;
    }
  }
</script>

{#if documents.length || files.length || uploads.length}
  <ul aria-label="Attached documents">
    {#each documents as document (document.document_id)}
      <li>
        <AttachedDocument {document} />
        <button type="button" class="remove" aria-label={`Remove ${document.name}`} onclick={() => void remove(document.sha256)}>×</button>
      </li>
    {/each}
    {#each files as file (file.sha256)}
      <li>
        <AttachedFile {file} />
        <button type="button" class="remove" aria-label={`Remove ${file.name}`} onclick={() => void remove(file.sha256)}>×</button>
      </li>
    {/each}
    {#each uploads as upload (upload.id)}
      <li>
        <div class="upload" class:failed={upload.error}>
          {#if upload.error}
            <p role="alert">
              <strong>{upload.name}</strong> {upload.error}
              {#if upload.remedy === "apps"}
                <button type="button" class="link" onclick={() => currentTab.set("apps")}>Open Apps</button>
              {:else if upload.remedy === "permissions"}
                <button type="button" class="link" onclick={() => openAppPermissions(permissionHolder)}>Open Permissions</button>
              {/if}
            </p>
          {:else}
            <span><strong>{upload.name}</strong> {status(upload)}</span>
            <progress aria-label={`Preparing ${upload.name}`} value={share(upload)}></progress>
          {/if}
        </div>
        <button type="button" class="remove" aria-label={`${upload.error ? "Dismiss" : "Cancel"} ${upload.name}`}
          onclick={() => dismissDocumentUpload(upload.id)}>×</button>
      </li>
    {/each}
  </ul>
  {#if removeError}<p role="alert">{removeError}</p>{/if}
{/if}

<style>
  ul {
    width: 100%;
    max-width: 46rem;
    display: grid;
    gap: 0.4rem;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: flex;
    gap: 0.4rem;
    align-items: flex-start;
    min-width: 0;
  }
  .upload {
    display: grid;
    gap: 0.35rem;
    flex: 1;
    min-width: 0;
    padding: 0.5rem 0.7rem;
    border: 1px solid var(--color-border-hover);
    border-radius: 12px;
    background: var(--color-surface-raised);
    font-size: 0.82rem;
    overflow-wrap: anywhere;
  }
  .failed {
    border-color: var(--color-danger-border);
  }
  progress {
    width: 100%;
    height: 0.4rem;
    accent-color: var(--color-accent);
  }
  p {
    margin: 0;
    color: var(--color-danger-text);
    font-size: 0.82rem;
  }
  .remove {
    flex: none;
    width: 2rem;
    height: 2rem;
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
  .link {
    min-height: 1.5rem;
    padding: 0;
    border: 0;
    background: none;
    color: var(--color-accent-text);
    font: inherit;
    text-decoration: underline;
    cursor: pointer;
  }
</style>
