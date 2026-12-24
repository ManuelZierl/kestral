<script lang="ts">
  import { onMount, untrack } from "svelte";
  import { startAddressSync } from "$lib/shell/address";
  import AppsPage from "$lib/apps/AppsPage.svelte";
  import ChatSurface from "$lib/chat/ChatSurface.svelte";
  import HostShell from "$lib/shell/HostShell.svelte";
  import RemoteConnection from "$lib/shell/RemoteConnection.svelte";
  import {
    needsRemoteConnection,
    remoteConnectionAuthenticated,
    restoreRemoteConnection,
  } from "$lib/hostTransport";
  import SettingsPage from "$lib/settings/SettingsPage.svelte";
  import StuffPage from "$lib/stuff/StuffPage.svelte";
  import SystemPage from "$lib/system/SystemPage.svelte";
  import {
    bootstrapFailed,
    currentTab,
    initializeHost,
    shellError,
    startPolling,
    disconnectWorkspace,
    hostInitialized,
    type Tab,
  } from "$lib/stores/hostState";
  import { workspaceSession } from "$lib/stores/workspace";

  let mounted = $state(false);
  const connected = $derived(!needsRemoteConnection() || $remoteConnectionAuthenticated);

  $effect(() => {
    if (connected && $hostInitialized) return untrack(() => startAddressSync());
  });

  onMount(() => {
    let active = true;
    const unsubscribe = remoteConnectionAuthenticated.subscribe((authenticated) => {
      if (needsRemoteConnection() && !authenticated) disconnectWorkspace();
    });
    void (async () => {
      if (needsRemoteConnection()) await restoreRemoteConnection();
      if (!active) return;
      mounted = true;
    })();
    return () => {
      active = false;
      unsubscribe();
      disconnectWorkspace();
    };
  });

  function remoteConnected() {
    // Authentication state is owned by hostTransport and updates `connected`.
  }

  async function hostReady() {
    const session = workspaceSession();
    await initializeHost();
    if (session === workspaceSession() && connected) startPolling();
  }

  function selectTab(tab: Tab) {
    currentTab.set(tab);
  }
</script>

{#if !mounted}
  <div class="startup" aria-hidden="true"></div>
{:else if connected}
  <HostShell
    tab={$currentTab}
    error={$shellError}
    onRetry={$bootstrapFailed ? initializeHost : null}
    onSelectTab={selectTab}
    onReady={hostReady}
  >
    {#if $currentTab === "chat"}
      <ChatSurface />
    {:else if $currentTab === "stuff"}
      <StuffPage />
    {:else if $currentTab === "settings"}
      <SettingsPage />
    {:else if $currentTab === "system"}
      <SystemPage />
    {/if}

    <!--
      Keep AppsPage mounted after first host render. A custom app screen can
      legitimately contain unsaved local UI state (for example a Daily Review
      note draft). Switching to Chat or Settings is navigation, not an explicit
      discard action, so it must not destroy the iframe and its draft state.
      `hidden` removes the inactive workspace from layout/accessibility while
      preserving the surface binding and DOM state. App-owned durable data is
      still saved only through the normal host-managed data APIs.
    -->
    <div class:active-app-workspace={$currentTab === "apps"} class="app-workspace" aria-hidden={$currentTab === "apps" ? undefined : "true"}>
      <AppsPage />
    </div>
  </HostShell>
{:else}
  <RemoteConnection onConnected={remoteConnected} />
{/if}

<style>
  .startup {
    min-height: 100vh;
    min-height: 100dvh;
    background: var(--color-bg-gradient-b);
  }

  .app-workspace {
    display: none;
    min-height: 0;
    flex: 1;
  }

  .app-workspace.active-app-workspace {
    display: contents;
  }
</style>
