<script lang="ts">
  import { onMount } from "svelte";
  import { listChatImports, undoChatImport, type ChatImportView } from "$lib/api";
  import { foldText } from "$lib/textFold";
  import { counted } from "$lib/plural";
  import { refreshChatThreads } from "$lib/stores/chatThreads";
  import { currentTab } from "$lib/stores/hostState";
  import { identities, refreshIdentities } from "$lib/stores/identities";
  import type { ChatExport } from "./exports";
  import { omissionText, SOURCE_NAMES } from "./origin";
  import { importChats, knownChats } from "./transfer";

  const ROWS = 100;

  let imports = $state<ChatImportView[]>([]);
  let fileName = $state("");
  // Large and never changed in place, so not deeply reactive.
  let found = $state.raw<ChatExport | null>(null);
  let chosen = $state.raw<ReadonlySet<string>>(new Set());
  let filter = $state("");
  let rows = $state(ROWS);
  let identityId = $state("");
  let busy = $state<string | null>(null);
  let error = $state<string | null>(null);
  let done = $state<string | null>(null);
  let removing = $state<string | null>(null);

  const stateOf = $derived(knownChats(imports, found?.source ?? ""));
  const listed = $derived((found?.chats ?? []).filter((chat) => foldText(chat.title).includes(foldText(filter.trim()))));
  const selectable = $derived(listed.filter((chat) => stateOf(chat) !== "present"));
  const allChosen = $derived(selectable.length > 0 && selectable.every((chat) => chosen.has(chat.source_id)));
  const leftBehind = $derived.by(() => {
    const total = { other_versions: 0, tool_steps: 0, other: 0 };
    let files = 0;
    for (const chat of found?.chats ?? []) {
      if (!chosen.has(chat.source_id)) continue;
      total.other_versions += chat.omitted.other_versions;
      total.tool_steps += chat.omitted.tool_steps;
      total.other += chat.omitted.other;
      files += chat.messages.reduce((sum, message) => sum + message.attachments.length, 0);
    }
    return omissionText(total, files);
  });
  const dateFormat = new Intl.DateTimeFormat(undefined, { dateStyle: "medium" });
  const date = (iso: string) => dateFormat.format(new Date(iso));

  async function refreshImports() {
    imports = await listChatImports();
  }

  onMount(() => {
    void Promise.all([refreshImports(), refreshIdentities()]).catch((failure) => (error = String(failure)));
  });

  /** Runs one step and shows what it is doing, or why it failed. */
  async function work(step: string, run: () => Promise<void>) {
    busy = step;
    error = null;
    done = null;
    try {
      await run();
    } catch (failure) {
      error = failure instanceof Error ? failure.message : String(failure);
    } finally {
      busy = null;
    }
  }

  function open(event: Event & { currentTarget: HTMLInputElement }) {
    const input = event.currentTarget;
    const file = input.files?.[0];
    if (!file) return;
    found = null;
    void work("Reading the file…", async () => {
      const { readChatExport } = await import("./exports");
      const read = await readChatExport(file);
      await refreshImports();
      fileName = file.name;
      filter = "";
      rows = ROWS;
      found = read;
      chosen = new Set(read.chats.filter((chat) => stateOf(chat) === "new").map((chat) => chat.source_id));
    }).finally(() => (input.value = ""));
  }

  function choose(ids: string[], wanted: boolean) {
    const next = new Set(chosen);
    for (const id of ids) wanted ? next.add(id) : next.delete(id);
    chosen = next;
  }

  function run() {
    const { source, chats } = found!;
    void work("Importing…", async () => {
      const wanted = chats.filter((chat) => chosen.has(chat.source_id));
      const result = await importChats(
        { source, file_name: fileName, identity_id: identityId || null },
        wanted,
        (share) => (busy = `Importing… ${Math.round(share * 100)} %`),
      );
      await Promise.all([refreshImports(), refreshChatThreads()]);
      found = null;
      done = `${counted(result.added, "chat")} added.${result.already_there > 0 ? ` ${counted(result.already_there, "chat")} already there.` : ""}`;
    });
  }

  function undo(entry: ChatImportView) {
    void work("Removing…", async () => {
      const result = await undoChatImport(entry.import_id);
      removing = null;
      await Promise.all([refreshImports(), refreshChatThreads()]);
      done = `${counted(result.deleted, "chat")} removed.${result.kept > 0 ? ` ${counted(result.kept, "chat")} kept, because you continued there.` : ""}`;
    });
  }
</script>

<section class="chat-import" aria-labelledby="chat-import-heading">
  <header>
    <h3 id="chat-import-heading">Import chats</h3>
    <p>
      Take over your chats from ChatGPT or Claude. Ask there for an export of your data, then choose the ZIP file here.
      It is read on this device, and Kestral stores only the chats you choose. No model reads them until you continue one.
    </p>
  </header>

  <label class="file" class:disabled={busy !== null}>
    Choose export file
    <input type="file" accept=".zip,.json,application/zip,application/json" disabled={busy !== null} onchange={open} />
  </label>

  {#if busy}<p role="status">{busy}</p>{/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#if done}
    <div class="success" role="status">
      <span>{done}</span>
      <button type="button" onclick={() => currentTab.set("chat")}>Open Chat</button>
    </div>
  {/if}

  {#if found}
    <div class="review">
      <strong>{SOURCE_NAMES[found.source]} · {counted(found.chats.length, "chat")}</strong>
      {#if found.unreadable.length > 0}
        <details class="problems">
          <summary>{counted(found.unreadable.length, "chat")} could not be read</summary>
          <ul>{#each found.unreadable.slice(0, ROWS) as title}<li>{title}</li>{/each}</ul>
        </details>
      {/if}
      <input type="search" bind:value={filter} oninput={() => (rows = ROWS)} placeholder="Filter by title" aria-label="Filter by title" />
      <label class="choice all">
        <input type="checkbox" checked={allChosen} disabled={selectable.length === 0} onchange={(event) => choose(selectable.map((chat) => chat.source_id), event.currentTarget.checked)} />
        {filter.trim() === "" ? "All chats that are not here yet" : "All listed chats"}
      </label>
      <ul class="chats" aria-label="Chats in this file">
        {#each listed.slice(0, rows) as chat (chat.source_id)}
          {@const state = stateOf(chat)}
          <li>
            <label class="choice">
              <input
                type="checkbox"
                checked={chosen.has(chat.source_id)}
                disabled={state === "present"}
                onchange={(event) => choose([chat.source_id], event.currentTarget.checked)}
              />
              <span class="chat">
                <span class="title">{chat.title}</span>
                <span class="hint">
                  {date(chat.updated_at)} · {counted(chat.messages.length, "message")}{state === "present" ? " · Already imported" : state === "changed" ? " · Changed since you imported it" : ""}
                </span>
              </span>
            </label>
          </li>
        {/each}
      </ul>
      {#if listed.length > rows}
        <button type="button" onclick={() => (rows += ROWS)}>Show more</button>
      {/if}
      {#if $identities.length > 0}
        <label class="field">
          Continue these chats as
          <select bind:value={identityId}>
            <option value="">Chat</option>
            {#each $identities as identity (identity.id)}<option value={identity.id}>{identity.display_name}</option>{/each}
          </select>
        </label>
      {/if}
      {#if leftBehind}<p class="hint">Not taken over: {leftBehind}.</p>{/if}
      <div class="actions">
        <button type="button" class="primary" disabled={busy !== null || chosen.size === 0} onclick={run}>Import {counted(chosen.size, "chat")}</button>
        <button type="button" disabled={busy !== null} onclick={() => (found = null)}>Cancel</button>
      </div>
    </div>
  {/if}

  {#if imports.length > 0}
    <div class="earlier">
      <h4>Earlier imports</h4>
      <ul>
        {#each imports as entry (entry.import_id)}
          {@const continued = entry.chats.filter((chat) => chat.continued).length}
          <li>
            <span class="chat">
              <span class="title">{SOURCE_NAMES[entry.source]} · {counted(entry.chats.length, "chat")}</span>
              <span class="hint">{date(entry.imported_at)} · {entry.file_name}</span>
            </span>
            {#if removing === entry.import_id}
              <div class="danger-review">
                <span>
                  Delete the chats of this import permanently?{continued > 0 ? ` ${counted(continued, "chat")} you continued here ${continued === 1 ? "stays" : "stay"}.` : ""}
                </span>
                <div class="actions">
                  <button type="button" class="danger" disabled={busy !== null} onclick={() => undo(entry)}>Delete {counted(entry.chats.length - continued, "chat")}</button>
                  <button type="button" disabled={busy !== null} onclick={() => (removing = null)}>Keep them</button>
                </div>
              </div>
            {:else if continued < entry.chats.length}
              <button type="button" disabled={busy !== null} onclick={() => (removing = entry.import_id)}>Undo import</button>
            {/if}
          </li>
        {/each}
      </ul>
    </div>
  {/if}
</section>

<style>
  .chat-import, header, .review, .success, .danger-review, .earlier, .field { display: grid; gap: 0.7rem; min-width: 0; }
  .chat-import { margin-top: 1.5rem; border-top: 1px solid var(--color-border-subtle); padding-top: 1.2rem; }
  h3, h4, p { margin: 0; }
  .hint, header p { color: var(--color-text-muted); }
  .hint { font-size: 0.85rem; }
  ul { list-style: none; margin: 0; padding: 0; }
  button, .file { width: fit-content; min-height: 2.5rem; border: 1px solid var(--color-border-strong); border-radius: 0.65rem; background: var(--color-surface-raised); color: var(--color-text); padding: 0.5rem 0.8rem; font: inherit; cursor: pointer; }
  .file { display: inline-flex; align-items: center; }
  .file input { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
  .file:focus-within { outline: 2px solid var(--color-focus-ring); outline-offset: 2px; }
  .file.disabled, button:disabled { opacity: 0.6; cursor: default; }
  button.primary { border-color: var(--color-accent); background: var(--color-accent); color: var(--color-accent-contrast); }
  button.danger { border-color: var(--color-danger-border); background: var(--color-danger-soft); color: var(--color-danger-text); }
  .review { border: 1px solid var(--color-border); border-radius: 0.8rem; padding: 0.8rem; }
  .review input[type="search"], select { min-width: 0; width: 100%; min-height: 2.5rem; border: 1px solid var(--color-border-strong); border-radius: 0.65rem; padding: 0.4rem 0.7rem; background: var(--color-surface-raised); color: var(--color-text); font: inherit; }
  .choice { display: flex; align-items: flex-start; gap: 0.6rem; min-width: 0; padding: 0.35rem 0; }
  .choice input { flex: none; width: 1.2rem; height: 1.2rem; margin: 0.1rem 0 0; }
  .all { font-weight: 600; }
  .chats { max-height: 22rem; overflow-y: auto; border-block: 1px solid var(--color-border-subtle); }
  .chat { display: grid; gap: 0.1rem; min-width: 0; }
  .title { overflow-wrap: anywhere; }
  .actions { display: flex; flex-wrap: wrap; gap: 0.6rem; }
  .problems ul { max-height: 10rem; overflow-y: auto; padding: 0.4rem 0 0 1rem; overflow-wrap: anywhere; }
  .earlier li { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 0.6rem; border-top: 1px solid var(--color-border-subtle); padding: 0.6rem 0; }
  .success { border: 1px solid var(--color-success-border); background: var(--color-success-soft); border-radius: 0.8rem; padding: 0.8rem; }
  .danger-review { flex: 1 1 100%; border: 1px solid var(--color-danger-border); background: var(--color-danger-soft); border-radius: 0.8rem; padding: 0.8rem; }
  .error { color: var(--color-danger-text); overflow-wrap: anywhere; }
</style>
