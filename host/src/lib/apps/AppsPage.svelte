<script lang="ts">
  import { isKernelBusy } from "$lib/commandError";
  import { onMount, untrack } from "svelte";
  import {
    listInstalledApps,
    setAppEnabled,
    type AppStatusView,
    type InstalledApp,
  } from "$lib/api";
  import { apps as installedApps, refreshApps } from "$lib/stores/apps";
  import { isInternalPrincipal } from "$lib/identities/principals";
  import { refreshGrants } from "$lib/stores/grants";
  import { refreshHost } from "$lib/stores/hostState";
  import AppManagerCard from "$lib/apps/AppManagerCard.svelte";
  import InstallPanel from "$lib/apps/InstallPanel.svelte";
  import LoadingIndicator from "$lib/shell/LoadingIndicator.svelte";
  import SurfaceRenderer from "$lib/apps/SurfaceRenderer.svelte";
  import { missingRequestedCapabilities } from "$lib/apps/appMetadata";
  import { hasUsableFocusedApp } from "$lib/apps/appReadiness";
  import { openAppPermissions } from "$lib/stores/navigation";
  import { standaloneSurfaces } from "$lib/apps/standaloneSurfaces";
  import { grants } from "$lib/stores/grants";
  import { activeAppId, currentTab, hostInitialized } from "$lib/stores/hostState";
  import { listenHostStateScope } from "$lib/hostTransport";
  import RoutinesSurface from "$lib/routines/RoutinesSurface.svelte";

  const developerGuideUrl = "https://manuelzierl.github.io/kestral/writing-apps.html";

  let managedApps = $state<AppStatusView[]>([]);
  let loaded = $state(false);
  let busy = $state(false);
  let waitingForKernel = $state(false);
  let busyMessage = $state("Loading apps…");
  let error = $state<string | null>(null);
  let showInstaller = $state(false);
  let retryTimer: ReturnType<typeof setTimeout> | null = null;
  let mounted = false;

  // A tool server the owner connected has no package, but it is theirs.
  const isOwn = (app: AppStatusView) => !app.bundled || app.id.startsWith("mcp-");
  const ownApps = $derived(managedApps.filter(isOwn));
  const bundledApps = $derived(managedApps.filter((app) => !isOwn(app)));
  const failedApps = $derived(managedApps.filter((app) => !app.bundled && app.status === "failed"));
  // The first-app card brings the page's buttons itself.
  const showFirstApp = $derived(loaded && !showInstaller && !hasUsableFocusedApp(managedApps));

  function scheduleBusyRetry() {
    if (!mounted || retryTimer !== null) return;
    retryTimer = setTimeout(() => {
      retryTimer = null;
      void load();
    }, 1000);
  }

  async function load() {
    if (busy) {
      scheduleBusyRetry();
      return;
    }
    const keepVisible = loaded;
    busy = true;
    waitingForKernel = false;
    busyMessage = keepVisible ? "Refreshing apps…" : "Loading apps…";
    if (!keepVisible) loaded = false;
    error = null;
    try {
      const statuses = await listInstalledApps();
      await refreshApps();
      managedApps = statuses.filter((app) => !isInternalPrincipal(app.id));
      loaded = true;
    } catch (failure) {
      const message = String(failure);
      if (isKernelBusy(failure)) {
        error = null;
        waitingForKernel = true;
        busyMessage = "Waiting for the host…";
        scheduleBusyRetry();
      } else {
        error = message;
      }
      if (!keepVisible) loaded = false;
    } finally {
      busy = false;
    }
  }

  function installedFor(id: string): InstalledApp | undefined {
    return $installedApps.find((record) => record.manifest.app_id === id);
  }

  async function openExternal(url: string) {
    try {
      const { openUrl } = await import("@tauri-apps/plugin-opener");
      await openUrl(url);
    } catch {
      window.open(url, "_blank", "noopener,noreferrer");
    }
  }

  async function onChanged(next: AppStatusView[]) {
    managedApps = next.filter((app) => !isInternalPrincipal(app.id));
    busy = true;
    waitingForKernel = false;
    busyMessage = "Updating apps…";
    error = null;
    try {
      await refreshApps();
      await refreshGrants(true);
    } catch (failure) {
      const message = String(failure);
      if (isKernelBusy(failure)) {
        waitingForKernel = true;
        busyMessage = "Waiting for the host…";
        scheduleBusyRetry();
      } else {
        error = message;
      }
    } finally {
      busy = false;
    }
  }

  onMount(() => {
    mounted = true;
    // Another window, or Settings → Tool servers, may change the installed apps.
    const unlisten = listenHostStateScope("apps", () => void load());
    return () => {
      void unlisten.then((stop) => stop());
      mounted = false;
      if (retryTimer !== null) clearTimeout(retryTimer);
    };
  });

  // AppsPage stays mounted to preserve custom-surface drafts, but its manager
  // snapshot must not race startup activation. A failed bootstrap leaves this
  // false; a successful retry flips it back and starts a fresh load.
  // This page stays mounted, so it reads the list again each time the manager
  // itself is shown.
  $effect(() => {
    if (!$hostInitialized) return;
    const shown = $currentTab === "apps" && $activeAppId === null;
    untrack(() => {
      if (shown || !loaded) void load();
    });
  });

  const activeApp = $derived(
    error === null
      ? $installedApps.find((app) => app.manifest.app_id === $activeAppId)
      : undefined,
  );
  const activeSurfaces = $derived(activeApp ? standaloneSurfaces(activeApp.manifest) : []);
  // While a surface names the permission it was refused, the general line would
  // only say the same thing again.
  let refusalNotices = $state(0);
  const missing = $derived(activeApp ? missingRequestedCapabilities(activeApp.manifest, $grants) : []);
</script>

{#if $activeAppId && activeApp && activeSurfaces.length > 0}
  <section class="app-screen">
    {#if busy || waitingForKernel}
      <p class="status" role="status">{busyMessage}</p>
    {/if}
    {#if error}
      <p class="load-error" role="alert">Could not load apps: {error}</p>
    {/if}
    {#if missing.length > 0 && refusalNotices === 0}
      <p class="permissions-note" role="status">
        {missing.length} permission{missing.length === 1 ? "" : "s"} not granted. The app is running; actions that need {missing.length === 1 ? "it" : "them"} are refused.
        <button type="button" onclick={() => openAppPermissions(activeApp.manifest.app_id)}>Review permissions</button>
      </p>
    {/if}
    {#if $activeAppId === "routines"}
      <RoutinesSurface />
    {:else}
      {#each activeSurfaces as surface (surface.name)}
        <SurfaceRenderer
          app={activeApp}
          {surface}
          fill
          onOutcome={refreshHost}
          onRefusal={(shown) => (refusalNotices += shown ? 1 : -1)}
        />
      {/each}
    {/if}
  </section>
{:else}
  <section class="stack">
    <header class="page-header">
      <div>
        <p class="eyebrow">Your workspace</p>
        <h2>Apps</h2>
        <p class="intro">Install focused AI apps for the work you actually do. Each app keeps its own interface and only gets the permissions you approve.</p>
      </div>
      {#if !showFirstApp}
        <div class="header-actions">
          <button type="button" onclick={() => { showInstaller = !showInstaller; }} aria-expanded={showInstaller}>
            {showInstaller ? "Close installer" : "Install an app"}
          </button>
          <button class="secondary" type="button" onclick={() => void openExternal(developerGuideUrl)}>Build your own</button>
        </div>
      {/if}
    </header>

    {#if showInstaller}
      <InstallPanel onInstalled={onChanged} />
    {/if}

    {#if (busy || waitingForKernel) && !loaded}
      <LoadingIndicator fill label={busyMessage} />
    {/if}

    {#if error}
      <div class="load-error" role="alert">
        <p class="error">{error}</p>
        <button type="button" onclick={() => void load()} disabled={busy}>Refresh state</button>
      </div>
    {/if}

    {#if loaded && failedApps.length > 0}
      <section class="health-card danger-card" aria-labelledby="failed-apps-title">
        <div>
          <p class="eyebrow danger-eyebrow">Needs attention</p>
          <h3 id="failed-apps-title">{failedApps.length} app{failedApps.length === 1 ? "" : "s"} failed to start</h3>
          <p>{failedApps.map((app) => app.display_name).join(", ")}: the reason and <strong>Retry</strong> are on the card below.</p>
        </div>
      </section>
    {/if}

    {#if showFirstApp}
      <section class="first-app" aria-labelledby="first-app-title">
        <div>
          <p class="eyebrow">Start here</p>
          <h3 id="first-app-title">Make Kestral useful for one real job</h3>
          <p>
            Kestral's bundled apps keep the host operational, but they do not count as your first focused app. Install an app you can use directly, or build a small one around a workflow you repeat.
          </p>
        </div>
        <div class="first-app-actions">
          <button class="primary" type="button" onclick={() => { showInstaller = true; }}>Install an app</button>
          <button type="button" onclick={() => void openExternal(developerGuideUrl)}>Build your own</button>
        </div>
        <p class="trust-note">Before installation, Kestral inspects the package without running it and shows the permissions it requests.</p>
      </section>
    {/if}

    {#if loaded && managedApps.length > 0}
      {#if ownApps.length > 0}
        <div class="app-list" aria-label="Your apps">
          <h3>Your apps</h3>
          {#each ownApps as app (app.id)}
            <AppManagerCard {app} installedApp={installedFor(app.id)} {onChanged} />
          {/each}
        </div>
      {/if}
      {#if bundledApps.length > 0}
        <details class="bundled-apps">
          <summary>Bundled with Kestral ({bundledApps.length})</summary>
          <div class="app-list" aria-label="Bundled apps">
            {#each bundledApps as app (app.id)}
              <AppManagerCard {app} installedApp={installedFor(app.id)} {onChanged} />
            {/each}
          </div>
        </details>
      {/if}
    {/if}
  </section>
{/if}

<style>
  .stack { margin-top: 1rem; display: grid; gap: 1rem; }
  .page-header, .first-app, .health-card {
    background: var(--color-surface);
    border: 1px solid var(--color-border);
    border-radius: 16px;
    padding: 1.1rem;
  }
  .page-header { display: flex; justify-content: space-between; gap: 1rem; align-items: flex-start; flex-wrap: wrap; }
  .page-header > div:first-child, .first-app > div:first-child, .health-card > div:first-child { min-width: min(100%, 20rem); max-width: 48rem; }
  h2, h3, .intro, .eyebrow, .first-app p, .health-card p { margin: 0; }
  h2 { font-size: 1.35rem; }
  h3 { margin-top: 0.15rem; font-size: 1.05rem; }
  .intro, .first-app p, .health-card p, .status { color: var(--color-text-muted); }
  .intro, .first-app > div:first-child p:last-child, .health-card > div:first-child p:last-child { margin-top: 0.4rem; line-height: 1.5; }
  .eyebrow { color: var(--color-accent); font-size: 0.75rem; font-weight: 700; letter-spacing: 0.08em; text-transform: uppercase; }
  .danger-eyebrow { color: var(--color-danger-text); }
  .header-actions, .first-app-actions { display: flex; gap: 0.5rem; flex-wrap: wrap; }
  .first-app, .health-card { display: grid; gap: 1rem; }
  .danger-card { border-color: var(--color-danger-border); background: var(--color-danger-soft); }
  .trust-note { padding-top: 0.8rem; border-top: 1px solid var(--color-border); font-size: 0.82rem; }
  .app-list { display: grid; gap: 1rem; }
  .app-list h3 { margin: 0; }
  .bundled-apps summary { cursor: pointer; font-weight: 600; padding: 0.25rem 0; }
  .bundled-apps .app-list { margin-top: 0.75rem; }
  button { border: 1px solid var(--color-border-strong); border-radius: 8px; background: var(--color-surface); color: var(--color-text); padding: 0.55rem 0.9rem; cursor: pointer; }
  button.primary { border-color: transparent; background: var(--color-accent); color: var(--color-accent-contrast); }
  button.secondary { color: var(--color-accent); }
  button:disabled { opacity: 0.5; cursor: default; }
  .error { margin: 0; color: var(--color-danger-text); }
  .status { margin: 0; }
  .load-error { display: flex; align-items: center; justify-content: space-between; gap: 0.75rem; flex-wrap: wrap; margin: 0; color: var(--color-danger-text); }
  .app-screen { flex: 1; min-height: 0; display: flex; flex-direction: column; overflow-y: auto; }
  .permissions-note { display: flex; flex-wrap: wrap; align-items: center; gap: 0.5rem 0.75rem; margin: 0.75rem 1rem; color: var(--color-text-muted); font-size: 0.85rem; }

  @media (max-width: 40em) {
    .header-actions, .first-app-actions { width: 100%; }
    .header-actions button, .first-app-actions button { flex: 1 1 10rem; }
  }
</style>
