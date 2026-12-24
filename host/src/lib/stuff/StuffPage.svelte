<script lang="ts">
  import { counted } from "$lib/plural";
  import { onDestroy, onMount, tick, untrack } from "svelte";
  import { scrollTargetIntoView } from "$lib/a11y/scroll";
  import {
    artifacts,
    artifactsLoaded,
    changeRetention,
    grantArtifactAccessAndRefresh,
  } from "$lib/stores/artifacts";
  import { grants, grantsLoaded, issueEditorGrantAndRefresh } from "$lib/stores/grants";
  import { memoryProviders, missingMemoryGrants } from "$lib/stuff/memoryAccess";
  import { shellError } from "$lib/stores/hostState";
  import { artifactTarget } from "$lib/stores/navigation";
  import ArtifactCard from "$lib/stuff/ArtifactCard.svelte";
  import { artifactPreview, artifactTitle, isModelReply } from "$lib/stuff/artifactRenderer";
  import { appName } from "$lib/stuff/appName";
  import { apps } from "$lib/stores/apps";
  import EmptyState from "$lib/shell/EmptyState.svelte";
  import LoadingIndicator from "$lib/shell/LoadingIndicator.svelte";
  import { artifactRetention, type ArtifactAccessTarget } from "$lib/api";
  import {
    CHAT_APP_ID,
    chatCanAccessAllArtifacts,
    chatCanAccessArtifact,
  } from "$lib/stuff/artifactAccess";

  let query = $state("");
  let selectedType = $state("");
  const PAGE_SIZE = 20;
  let rules = $state<Record<string, number>>({});
  let retentionType = $state("");
  let days = $state<number | undefined>();
  let policyStatus = $state("");
  let saving = $state(false);
  let showModelReplies = $state(false);
  let page = $state(0);

  onMount(() => void loadRules());

  async function loadRules() {
    try {
      rules = await artifactRetention();
    } catch (error) {
      policyStatus = String(error);
    }
  }
  function chooseRetentionType() {
    days = Object.hasOwn(rules, retentionType) ? rules[retentionType] : undefined;
    policyStatus = "";
  }
  async function savePolicy() {
    const kind = retentionType;
    const next = days ?? null;
    saving = true;
    try {
      await changeRetention(kind, next);
      policyStatus = next ? `Retention set to ${counted(next, "day")}.` : "Automatic purge disabled.";
      await loadRules();
    } catch (error) {
      policyStatus = String(error);
    } finally {
      saving = false;
    }
  }
  // The same whole-day rule the host applies when the setting is saved.
  const purgedOnApply = $derived.by(() => {
    if (!retentionType || !days) return 0;
    const now = Date.now();
    return $artifacts.filter((artifact) =>
      artifact.artifact_type === retentionType
      && !artifact.purge
      && Math.floor((now - Date.parse(artifact.provenance.recorded_at)) / 86_400_000) >= days!,
    ).length;
  });
  let selectedProducer = $state("");
  let grantingTarget = $state<string | null>(null);
  let accessError = $state<string | null>(null);
  let handledArtifactRequest = 0;
  let highlightedArtifactId = $state<string | null>(null);
  let highlightTimer: ReturnType<typeof setTimeout> | null = null;

  const artifactTypes = $derived([...new Set($artifacts.map((artifact) => artifact.artifact_type))].sort());
  const producers = $derived([...new Set($artifacts.map((artifact) => artifact.provenance.produced_by))].sort());
  const retentionTypes = $derived([...new Set([...artifactTypes, ...Object.keys(rules)])].sort());
  const newestFirst = $derived([...$artifacts].sort((a, b) =>
    Date.parse(b.provenance.recorded_at) - Date.parse(a.provenance.recorded_at)
      || a.artifact_id.localeCompare(b.artifact_id),
  ));
  const modelReplyCount = $derived($artifacts.filter(isModelReply).length);
  function producerName(appId: string): string {
    return appName($apps, appId);
  }
  const filteredArtifacts = $derived.by(() => {
    const needle = query.trim().toLocaleLowerCase();
    return newestFirst.filter((artifact) => {
      // Choosing their type is asking for them too.
      if (isModelReply(artifact) && !showModelReplies && selectedType !== artifact.artifact_type) return false;
      if (selectedType && artifact.artifact_type !== selectedType) return false;
      if (selectedProducer && artifact.provenance.produced_by !== selectedProducer) return false;
      if (!needle) return true;
      return `${artifactTitle(artifact)} ${artifact.artifact_type} ${producerName(artifact.provenance.produced_by)} ${artifactPreview(artifact)}`
        .toLocaleLowerCase()
        .includes(needle);
    });
  });
  const pageCount = $derived(Math.max(1, Math.ceil(filteredArtifacts.length / PAGE_SIZE)));
  const currentPage = $derived(Math.min(page, pageCount - 1));
  const pageArtifacts = $derived(filteredArtifacts.slice(currentPage * PAGE_SIZE, (currentPage + 1) * PAGE_SIZE));
  const chatHasAllArtifacts = $derived(chatCanAccessAllArtifacts($grants));

  $effect(() => {
    const target = $artifactTarget;
    if (!target || target.request === handledArtifactRequest || !$artifactsLoaded) return;
    handledArtifactRequest = target.request;
    const wanted = $artifacts.find((artifact) => artifact.artifact_id === target.artifactId);
    if (!wanted) {
      artifactTarget.update((current) => current?.request === target.request ? null : current);
      return;
    }

    query = "";
    selectedType = "";
    selectedProducer = "";
    if (isModelReply(wanted)) showModelReplies = true;
    const position = untrack(() => newestFirst
      .filter((artifact) => showModelReplies || !isModelReply(artifact))
      .findIndex((artifact) => artifact.artifact_id === target.artifactId));
    page = Math.floor(Math.max(0, position) / PAGE_SIZE);
    highlightedArtifactId = target.artifactId;
    if (highlightTimer) clearTimeout(highlightTimer);
    void tick().then(() => {
      const element = document.getElementById(`artifact-${target.artifactId}`);
      element?.focus({ preventScroll: true });
      scrollTargetIntoView(element);
    });
    highlightTimer = setTimeout(() => {
      highlightedArtifactId = null;
      artifactTarget.update((current) => current?.request === target.request ? null : current);
    }, 3000);
  });

  onDestroy(() => {
    if (highlightTimer) clearTimeout(highlightTimer);
  });

  const providers = $derived(memoryProviders($apps));
  let requestingMemory = $state<string | null>(null);

  function memoryFor(artifactId: string) {
    return providers.map((provider) => ({
      ...provider,
      allowed: !missingMemoryGrants($grants, provider.id, artifactId)
        .some((request) => request.scope.kind === "exact-capability" && request.scope.capability === "memory.put"),
    }));
  }

  async function addToMemory(providerId: string, artifactId: string) {
    if (requestingMemory !== null) return;
    requestingMemory = artifactId;
    accessError = null;
    try {
      // One trusted dialog each; declining one leaves the other untouched.
      for (const request of missingMemoryGrants($grants, providerId, artifactId)) {
        await issueEditorGrantAndRefresh(request);
      }
    } catch (failure) {
      accessError = String(failure);
    } finally {
      requestingMemory = null;
    }
  }

  async function allowChat(target: ArtifactAccessTarget) {
    const key = target.kind === "all-artifacts" ? "all" : target.artifact_id;
    if (grantingTarget !== null) return;
    grantingTarget = key;
    accessError = null;
    try {
      await grantArtifactAccessAndRefresh(CHAT_APP_ID, target);
    } catch (failure) {
      accessError = String(failure);
    } finally {
      grantingTarget = null;
    }
  }
</script>

<section class="stack">
  {#if !$artifactsLoaded && $shellError}
    <EmptyState title="Couldn't load artifacts" message="Something went wrong reaching the host. Retrying automatically…" />
  {:else if !$artifactsLoaded}
    <LoadingIndicator fill label="Loading artifacts…" />
  {:else if $artifacts.length === 0}
    <EmptyState title="Nothing here yet" message="Use Chat or an app to create something." />
  {:else}
    <section class="chat-access" aria-labelledby="chat-access-heading">
      <div>
        <h2 id="chat-access-heading">Chat access</h2>
        <p>
          Choose which artifacts Chat may list and read. Each use remains recorded and follows its approval setting.
        </p>
      </div>
      {#if !$grantsLoaded}
        <span class="access-state" role="status">Checking access…</span>
      {:else if chatHasAllArtifacts}
        <span class="access-state allowed">Chat can use all current and future artifacts</span>
      {:else}
        <button
          type="button"
          disabled={grantingTarget !== null}
          onclick={() => void allowChat({ kind: "all-artifacts" })}
        >{grantingTarget === "all" ? "Requesting…" : "Allow all artifacts"}</button>
      {/if}
      {#if accessError}<p class="access-error" role="alert">{accessError}</p>{/if}
    </section>
    <div class="filters" aria-label="Artifact filters">
      <label class="search">
        <span>Search</span>
        <input bind:value={query} type="search" placeholder="Search artifacts" oninput={() => (page = 0)} />
      </label>
      <label>
        <span>Type</span>
        <select bind:value={selectedType} onchange={() => (page = 0)}>
          <option value="">All types</option>
          {#each artifactTypes as type}<option value={type}>{type}</option>{/each}
        </select>
      </label>
      <label>
        <span>Made by</span>
        <select bind:value={selectedProducer} onchange={() => (page = 0)}>
          <option value="">All apps</option>
          {#each producers as producer}<option value={producer}>{producerName(producer)}</option>{/each}
        </select>
      </label>
    </div>
    {#if modelReplyCount > 0}
      <label class="toggle">
        <input type="checkbox" bind:checked={showModelReplies} onchange={() => (page = 0)} />
        Show model replies ({modelReplyCount})
      </label>
    {/if}
    <form class="retention" aria-labelledby="retention-heading" onsubmit={event => { event.preventDefault(); void savePolicy(); }}>
      <h2 id="retention-heading">Retention</h2>
      <p>
        {#if Object.keys(rules).length === 0}
          Nothing is purged automatically.
        {:else}
          Purged automatically: {Object.entries(rules).map(([kind, kept]) => `${kind} after ${kept} ${kept === 1 ? "day" : "days"}`).join(", ")}.
        {/if}
      </p>
      <label>
        <span>Keep artifacts of type</span>
        <select bind:value={retentionType} disabled={saving} onchange={chooseRetentionType}>
          <option value="">Choose a type</option>
          {#each retentionTypes as type}<option value={type}>{type}</option>{/each}
        </select>
      </label>
      <label>
        <span>For days (blank keeps them)</span>
        <input type="number" min="1" max="36500" bind:value={days} disabled={saving || !retentionType} />
      </label>
      {#if retentionType && days}
        <p role="status">
          <strong>{purgedOnApply} {purgedOnApply === 1 ? "item" : "items"} will be purged now</strong>,
          from all apps and including hidden ones. Later ones are purged when Kestral starts after they turn {days} {days === 1 ? "day" : "days"} old.
          Purged titles and content cannot be recovered here; backups are unaffected.
        </p>
      {/if}
      <button type="submit" class:danger={purgedOnApply > 0} disabled={saving || !retentionType}>Apply retention</button>
      {#if policyStatus}<span role="status">{policyStatus}</span>{/if}
    </form>
    <p class="result-count" aria-live="polite">
      {filteredArtifacts.length} {filteredArtifacts.length === 1 ? "artifact" : "artifacts"}
    </p>
    {#each pageArtifacts as artifact (artifact.artifact_id)}
      <ArtifactCard
        {artifact}
        highlighted={highlightedArtifactId === artifact.artifact_id}
        chatAccessReady={$grantsLoaded}
        chatCanAccess={chatCanAccessArtifact($grants, artifact.artifact_id)}
        grantingChatAccess={grantingTarget === artifact.artifact_id}
        onGrantChat={() => void allowChat({ kind: "artifact", artifact_id: artifact.artifact_id })}
        memory={memoryFor(artifact.artifact_id)}
        requestingMemory={requestingMemory !== null}
        onAddToMemory={(providerId) => void addToMemory(providerId, artifact.artifact_id)}
      />
    {:else}
      {#if query.trim() || selectedType || selectedProducer}
        <EmptyState title="No matching artifacts" message="Change or clear the filters to see more results." />
      {:else}
        <EmptyState title="Only model replies so far" message="Select “Show model replies” above to see them." />
      {/if}
    {/each}
    {#if pageCount > 1}
      <nav class="pages" aria-label="Artifact pages">
        <button type="button" disabled={currentPage === 0} onclick={() => (page = currentPage - 1)}>Newer</button>
        <span>Page {currentPage + 1} of {pageCount}</span>
        <button type="button" disabled={currentPage + 1 >= pageCount} onclick={() => (page = currentPage + 1)}>Older</button>
      </nav>
    {/if}
  {/if}
</section>

<style>
  .stack {
    overflow-wrap: anywhere;
    grid-template-columns: minmax(0, 1fr);
    min-width: 0;
    margin-top: 1rem;
    display: grid;
    gap: 1rem;
  }
  label.toggle {
    display: flex;
    align-items: center;
    justify-content: flex-start;
    gap: 0.5rem;
  }
  .toggle input {
    width: 1.5rem;
    min-height: 1.5rem;
  }
  .retention {
    display: flex;
    flex-wrap: wrap;
    align-items: end;
    gap: 0.7rem;
    padding: 0.85rem 1rem;
    border: 1px solid var(--color-border);
    border-radius: 0.9rem;
    background: var(--color-surface);
  }
  .retention h2,
  .retention p {
    flex-basis: 100%;
    margin: 0;
  }
  .retention h2 {
    font-size: 0.95rem;
  }
  .retention p {
    color: var(--color-text-muted);
    font-size: 0.85rem;
  }
  .retention label {
    display: grid;
    gap: 0.25rem;
    font-size: 0.82rem;
  }
  .retention input,
  .retention select {
    max-width: 100%;
    border: 1px solid var(--color-border-strong);
    border-radius: 0.55rem;
    padding: 0.4rem 0.6rem;
    font: inherit;
  }
  .retention button.danger {
    border-color: var(--color-danger-border);
    background: var(--color-danger-soft);
    color: var(--color-danger-text);
  }
  .pages {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: center;
    gap: 0.75rem;
  }
  .filters > label {
    flex: 1 1 10rem;
  }
  .filters > .search {
    flex: 2 1 16rem;
  }
  .filters {
    min-width: 0;
    display: flex;
    flex-wrap: wrap;
    gap: 0.7rem;
    padding: 0.85rem;
    border: 1px solid var(--color-border);
    border-radius: 14px;
    background: var(--color-surface);
  }
  .chat-access {
    min-width: 0;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem 1rem;
    padding: 0.85rem 1rem;
    border: 1px solid var(--color-border);
    border-radius: 0.9rem;
    background: var(--color-surface);
  }
  .chat-access > div {
    flex: 1 1 22rem;
    min-width: min(100%, 16rem);
  }
  .chat-access h2,
  .chat-access p {
    margin: 0;
  }
  .chat-access h2 {
    font-size: 0.95rem;
  }
  .chat-access p {
    margin-top: 0.2rem;
    color: var(--color-text-muted);
    font-size: 0.82rem;
    line-height: 1.45;
  }
  button {
    min-height: 2.25rem;
    border: 1px solid var(--color-accent-border);
    border-radius: 0.6rem;
    background: var(--color-accent-soft);
    color: var(--color-accent-text);
    padding: 0.5em 0.8em;
    font: inherit;
    font-weight: 650;
  }
  button:disabled {
    cursor: wait;
    opacity: 0.7;
  }
  .access-state {
    color: var(--color-text-muted);
    font-size: 0.82rem;
    font-weight: 600;
  }
  .access-state.allowed {
    color: var(--color-success-text);
  }
  .access-error {
    flex-basis: 100%;
    margin: 0;
    color: var(--color-danger-text);
    font-size: 0.84rem;
  }
  label {
    min-width: 0;
    display: grid;
    gap: 0.25rem;
    color: var(--color-text-muted);
    font-size: 0.78rem;
    font-weight: 600;
  }
  input,
  select {
    width: 100%;
    min-width: 0;
    border: 1px solid var(--color-border-strong);
    border-radius: 9px;
    background: var(--color-surface-raised);
    color: var(--color-text);
    padding: 0.55rem 0.65rem;
    font: inherit;
  }
  .result-count {
    margin: -0.35rem 0;
    color: var(--color-text-muted);
    font-size: 0.82rem;
  }
  @media (max-width: 40em) {
    label.toggle {
    display: flex;
    align-items: center;
    justify-content: flex-start;
    gap: 0.5rem;
  }
  .toggle input {
    width: 1.5rem;
    min-height: 1.5rem;
  }
  .retention {
    display: flex;
    flex-wrap: wrap;
    align-items: end;
    gap: 0.7rem;
    padding: 0.85rem 1rem;
    border: 1px solid var(--color-border);
    border-radius: 0.9rem;
    background: var(--color-surface);
  }
  .retention h2,
  .retention p {
    flex-basis: 100%;
    margin: 0;
  }
  .retention h2 {
    font-size: 0.95rem;
  }
  .retention p {
    color: var(--color-text-muted);
    font-size: 0.85rem;
  }
  .retention label {
    display: grid;
    gap: 0.25rem;
    font-size: 0.82rem;
  }
  .retention input,
  .retention select {
    max-width: 100%;
    border: 1px solid var(--color-border-strong);
    border-radius: 0.55rem;
    padding: 0.4rem 0.6rem;
    font: inherit;
  }
  .retention button.danger {
    border-color: var(--color-danger-border);
    background: var(--color-danger-soft);
    color: var(--color-danger-text);
  }
  .pages {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: center;
    gap: 0.75rem;
  }
  .filters {
      grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
    }
    .search {
      grid-column: 1 / -1;
    }
  }
</style>
