<script lang="ts">
  // What one stored entry of an app contains, quoted from the host's own copy.
  // The host does not guess which field is a title, so it shows them all up to
  // a bound. The values are text the app stored, not statements by the host.
  import { onDestroy } from "svelte";
  import { getAppDataEntry, type StoredEntry } from "$lib/api";
  import { appDataName, isStoredEntry, sizeLabel } from "$lib/chrome/approvalSubjects";

  interface Props {
    /** Resource ids of a request; ids of other things are ignored. */
    ids: string[];
    appName: (appId: string) => string | undefined;
  }

  let { ids, appName }: Props = $props();

  const SHOWN = 3;
  const RETRIES = 4;
  const RETRY_MS = 1_000;

  const all = $derived([...new Set(ids)].filter(isStoredEntry));
  const shown = $derived(all.slice(0, SHOWN));
  let entries = $state<Record<string, StoredEntry>>({});
  const asked = new Set<string>();
  let closed = false;
  let timers: ReturnType<typeof setTimeout>[] = [];

  $effect(() => {
    for (const id of shown) {
      if (asked.has(id)) continue;
      asked.add(id);
      void load(id, RETRIES);
    }
  });
  onDestroy(() => {
    closed = true;
    timers.forEach(clearTimeout);
  });

  async function load(id: string, retries: number) {
    const entry = await getAppDataEntry(id).catch((): StoredEntry => ({ state: "unavailable" }));
    if (closed) return;
    entries[id] = entry;
    // The app may just be saving. The dialog stays usable meanwhile.
    if (entry.state === "unavailable" && retries > 0) {
      timers.push(setTimeout(() => void load(id, retries - 1), RETRY_MS));
    }
  }
</script>

{#each shown as id (id)}
  {@const entry = entries[id]}
  {@const name = appDataName(id, appName) ?? "This entry"}
  <section class="entry" aria-label={`Content of: ${name}`}>
    {#if entry?.state === "found"}
      <p><strong>{name}</strong> contains, as the app stored it:</p>
      <dl>
        {#each entry.fields as field}
          <dt>{field.name}</dt>
          <dd>
            {#if field.value.trim() === ""}<em>(blank)</em>{:else}{field.value}{/if}{#if field.truncated}<em>… (shortened)</em>{/if}
          </dd>
        {/each}
      </dl>
      {#if entry.content_bytes !== null}
        <p>It also has content of {sizeLabel(entry.content_bytes)}, which is not shown.</p>
      {/if}
      {#if entry.omitted > 0}
        <p>{entry.omitted} more field{entry.omitted === 1 ? " is" : "s are"} not shown.</p>
      {/if}
    {:else if entry?.state === "missing"}
      <p><strong>{name}</strong> does not exist now.</p>
    {:else if entry}
      <p>Kestral cannot read <strong>{name}</strong> right now, so its content is not shown.</p>
    {:else}
      <p>Reading what this entry contains…</p>
    {/if}
  </section>
{/each}
{#if all.length > SHOWN}
  <p>The content of {all.length - SHOWN} more entries is not shown.</p>
{/if}

<style>
  .entry {
    margin: 0.5rem 0;
    padding-inline-start: 0.65rem;
    border-inline-start: 2px solid currentColor;
    font-size: 0.85rem;
    overflow-wrap: anywhere;
  }
  p {
    margin: 0 0 0.3rem;
  }
  dl {
    display: grid;
    grid-template-columns: fit-content(40%) 1fr;
    gap: 0.15rem 0.75rem;
    max-height: 12rem;
    margin: 0 0 0.3rem;
    overflow: auto;
  }
  dt {
    font-weight: 600;
  }
  dd {
    margin: 0;
  }
</style>
