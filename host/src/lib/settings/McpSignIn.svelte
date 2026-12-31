<script lang="ts">
  import {
    cancelMcpSignIn,
    signOutMcpServer,
    startMcpSignIn,
    type McpServerStatusView,
    type McpSignInRequest,
    type McpSignInStatus,
  } from "$lib/api";
  import { openExternalUrl } from "$lib/hostTransport";
  import { hostOf } from "$lib/settings/mcpServerSettingsModel";

  let {
    server,
    status,
    disabled = false,
    onchange,
  }: {
    server: McpServerStatusView;
    status: McpSignInStatus;
    disabled?: boolean;
    onchange: () => Promise<void>;
  } = $props();

  /// The provider answers to the host, not to this page.
  const CHECK_EVERY_MS = 1500;

  /// What the owner is about to agree to.
  let request = $state<McpSignInRequest | null>(null);
  let opened = $state(false);
  let busy = $state<"starting" | "ending" | null>(null);
  let message = $state<string | null>(null);

  $effect(() => {
    if (!status.waiting) {
      request = null;
      return;
    }
    const timer = setInterval(() => void onchange(), CHECK_EVERY_MS);
    return () => clearInterval(timer);
  });

  async function run(what: "starting" | "ending", action: () => Promise<void>) {
    busy = what;
    message = null;
    try {
      await action();
    } catch (failure) {
      message = failure instanceof Error ? failure.message : String(failure);
    }
    await onchange();
    busy = null;
  }

  const start = () =>
    run("starting", async () => {
      const prepared = await startMcpSignIn(server.id);
      await onchange();
      opened = false;
      request = prepared;
    });

  const cancel = () => run("ending", () => cancelMcpSignIn(server.id));

  const signOut = () =>
    run("ending", async () => {
      const provider = hostOf(status.account?.issuer ?? "");
      const confirmed = await signOutMcpServer(server.id);
      if (!confirmed) {
        message = `Kestral has forgotten the sign-in, but ${provider} did not confirm that it is over. Remove Kestral from your account there too.`;
      }
    });

  async function openPage() {
    if (!request) return;
    message = null;
    try {
      await openExternalUrl(request.url);
      opened = true;
    } catch (failure) {
      message = failure instanceof Error ? failure.message : String(failure);
    }
  }
</script>

<div class="sign-in">
  {#if status.waiting}
    {#if request}
      <p>
        {#if opened}
          Finish signing in on the page of <strong>{hostOf(request.url)}</strong>. This changes by itself.
        {:else}
          <strong>{hostOf(request.url)}</strong> will ask you to sign in and to let Kestral use
          {server.display_name} as you. Continue only if you know this address.
        {/if}
      </p>
      {#if request.scopes.length > 0}
        <p class="detail">Access asked for: {request.scopes.join(", ")}</p>
      {/if}
      <div class="actions">
        <button type="button" class:primary={!opened} onclick={() => void openPage()}>
          {opened ? "Open the page again" : "Open sign-in page"}
        </button>
        <button type="button" disabled={busy !== null} onclick={() => void cancel()}>Cancel sign-in</button>
      </div>
    {:else}
      <p>{busy === "starting" ? "Finding out where to sign in…" : "A sign-in is open in another window."}</p>
      <div class="actions">
        <button type="button" disabled={busy === "ending"} onclick={() => void cancel()}>Cancel sign-in</button>
      </div>
    {/if}
  {:else if status.account}
    <p>Signed in at <strong>{hostOf(status.account.issuer)}</strong></p>
    {#if status.account.scopes.length > 0}
      <p class="detail">Access: {status.account.scopes.join(", ")}</p>
    {/if}
    {#if status.missing_scopes.length > 0}
      <p class="warning">
        A tool needs more access: {status.missing_scopes.join(", ")}. Sign in again to allow it.
      </p>
    {/if}
    <div class="actions">
      <button type="button" disabled={disabled || busy !== null} onclick={() => void start()}>
        {busy === "starting" ? "Preparing…" : "Sign in again"}
      </button>
      {#if !server.connected}
        <button type="button" disabled={disabled || busy !== null} onclick={() => void signOut()}>
          {busy === "ending" ? "Signing out…" : "Sign out"}
        </button>
      {/if}
    </div>
  {:else}
    <p>
      Sign in with your account to use this server. That alone allows no tool: you decide about
      those when you connect.
    </p>
    <div class="actions">
      <button type="button" class="primary" disabled={disabled || busy !== null} onclick={() => void start()}>
        {busy === "starting" ? "Preparing…" : "Sign in"}
      </button>
    </div>
  {/if}
  {#if message ?? status.error}
    <p class="error" role="alert">{message ?? status.error}</p>
  {/if}
</div>

<style>
  .sign-in {
    display: grid;
    gap: 0.4rem;
    font-size: 0.88rem;
  }
  p {
    margin: 0;
    overflow-wrap: anywhere;
  }
  .detail {
    color: var(--color-text-muted);
    font-size: 0.82rem;
  }
  .warning {
    color: var(--color-warning-text);
  }
  .error {
    color: var(--color-danger-text);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 0.4rem;
  }
  button {
    border: 1px solid var(--color-border-strong);
    border-radius: 10px;
    background: var(--color-surface-raised);
    color: var(--color-text);
    padding: 0.4rem 0.7rem;
    font-size: 0.85rem;
  }
  button.primary {
    border-color: var(--color-accent);
    background: var(--color-accent);
    color: var(--color-accent-contrast);
  }
</style>
