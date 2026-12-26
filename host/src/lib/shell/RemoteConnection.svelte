<script lang="ts">
  import "$lib/stores/theme";
  import { hasErrorCode, PairingCodeUsedError } from "$lib/commandError";
  import {
    HOST_UNREACHABLE_MESSAGE,
    cancelRemoteConnection,
    hostUnreachable,
    pairRemoteConnection,
    remoteSessionEnded,
    remoteUrlDefault,
    signInRemoteConnection,
  } from "$lib/hostTransport";
  import { passkeysAvailable } from "$lib/remotePasskeys";
  import { onMount } from "svelte";
  import { hasUnsentText } from "$lib/stores/tabDrafts";
  import { checkRemoteSetup, type RemoteSetupCheck } from "$lib/remoteSetupCheck";

  interface Props {
    onConnected: () => void;
  }

  let { onConnected }: Props = $props();
  let url = $state(remoteUrlDefault());
  let pairingCode = $state("");
  let connecting = $state(false);
  let error = $state<string | null>(null);
  let checking = $state(false);
  let checkResult = $state<RemoteSetupCheck | null>(null);
  /** Whether the host has an owner passkey yet; `null` while unknown. */
  let paired = $state<boolean | null>(null);

  onMount(() => {
    const openedUrl = url;
    void checkRemoteSetup(openedUrl, window.location.origin).then((result) => {
      if (url !== openedUrl) return;
      paired = result.paired ?? null;
      // The host answered, but not for this page: sign-in cannot work here.
      if (!result.ok && result.paired !== undefined) checkResult = result;
    });
  });

  async function checkConnection() {
    const checkedUrl = url;
    checking = true;
    try {
      const result = await checkRemoteSetup(checkedUrl, window.location.origin);
      if (url !== checkedUrl) return;
      checkResult = result;
      paired = result.paired ?? paired;
    } finally {
      checking = false;
    }
  }

  async function signIn() {
    await runConnection(() => signInRemoteConnection(url), "sign-in");
  }

  async function pair(event: SubmitEvent) {
    event.preventDefault();
    await runConnection(() => pairRemoteConnection(url, pairingCode), "pair");
  }

  async function runConnection(connect: () => Promise<void>, action: "sign-in" | "pair") {
    connecting = true;
    error = null;
    try {
      await connect();
      onConnected();
    } catch (failure) {
      const codeUsed = failure instanceof PairingCodeUsedError;
      const message = connectionErrorMessage(codeUsed ? failure.cause : failure, action);
      error = /origin not allowed/i.test(message)
        ? (await checkRemoteSetup(url, window.location.origin)).message
        : message;
      if (codeUsed) {
        error += ` ${CODE_USED}`;
        pairingCode = "";
      }
    } finally {
      connecting = false;
    }
  }

  // The host gives a pairing code away when pairing starts, so an attempt that
  // then fails leaves it used up.
  const CODE_USED = "The pairing code is now used up. Run host-server owner pair for a new one.";

  // A failed `fetch` to an unreachable host carries a bare browser message such
  // as "Failed to fetch", which tells the user nothing actionable. Validation and
  // auth failures already carry human-readable messages, so pass those through.
  function connectionErrorMessage(failure: unknown, action: "sign-in" | "pair"): string {
    if (failure instanceof DOMException) return passkeyErrorMessage(failure.name, action);
    if (hasErrorCode(failure, "host_unreachable")) {
      return `Could not connect to the Kestral backend at ${url}. Check the Host URL, backend, and tunnel. If the origins differ, verify HOST_REMOTE_ORIGIN matches this page.`;
    }
    const message = failure instanceof Error ? failure.message : String(failure);
    if (/pairing code is invalid or expired/i.test(message)) {
      return "That pairing code is wrong, expired or already used. Run host-server owner pair for a new one.";
    }
    return message;
  }

  function passkeyErrorMessage(name: string, action: "sign-in" | "pair"): string {
    if (name === "AbortError") return action === "pair" ? "Pairing was cancelled." : "Sign-in was cancelled.";
    if (name === "NotAllowedError") {
      return action === "pair"
        ? "No passkey was created."
        : "No passkey was used. If this browser is new, pair it below.";
    }
    if (name === "InvalidStateError" && action === "pair") {
      return "This device already has a passkey for Kestral, so sign in with it.";
    }
    return name === "SecurityError"
      ? "This address cannot use passkeys for this host. Open Kestral at the address it was set up for."
      : "The passkey could not be used. Try again.";
  }
</script>

{#snippet signInStep(primary: boolean)}
  <button
    type="button"
    class:secondary={!primary}
    onclick={signIn}
    disabled={connecting || !passkeysAvailable()}
  >
    {connecting ? "Waiting for passkey..." : "Sign in with passkey"}
  </button>
{/snippet}

{#snippet pairingStep(primary: boolean)}
  <form class="pairing" onsubmit={pair}>
    <p class="pairing-help">Run <code>host-server owner pair</code> through SSH, then enter the one-time code shown there.</p>
    <label>
      Pairing code
      <input
        class="code"
        bind:value={pairingCode}
        type="text"
        autocomplete="one-time-code"
        autocapitalize="off"
        autocorrect="off"
        spellcheck="false"
        required
      />
    </label>
    <button type="submit" class:secondary={!primary} disabled={connecting || !passkeysAvailable()}>
      {connecting ? "Waiting for passkey..." : "Pair this browser"}
    </button>
  </form>
{/snippet}

<main class="connection-page">
  <section class="connection-card">
    <p class="eyebrow">Kestral</p>
    <h1>Connect to your host</h1>
    <p class="description">
      Sign in with a passkey to use this browser as your trusted owner console. Kestral files, configuration, and provider secrets stay on the host.
    </p>
    {#if $hostUnreachable}
      <p class="session-ended" role="status">{HOST_UNREACHABLE_MESSAGE}</p>
    {:else if $remoteSessionEnded}
      <p class="session-ended" role="status">
        Your session ended. This happens when the host restarts or after a long pause.
        {hasUnsentText() ? "Sign in again with the same passkey and your unsent text is still here." : "Sign in again to continue."}
      </p>
    {/if}
    <label>
      Host URL
      <input bind:value={url} oninput={() => { checkResult = null; }} type="url" autocomplete="url" aria-describedby="host-url-help" required />
    </label>
    <p id="host-url-help" class="url-help">
      Usually this is the address of this page, which forwards <code>/api/</code> to Kestral.
      A separate backend address (such as <code>http://localhost:4310</code> in a two-port SSH tunnel)
      works only if the page's security policy and the host's allowed origin permit it.
    </p>
    <p class="connection-help">
      On your LAN, use a stable HTTPS hostname with a trusted certificate.
      <a href="https://manuelzierl.github.io/kestral/lan-access.html" target="_blank" rel="noopener noreferrer">Secure LAN setup</a>
    </p>
    <button type="button" class="secondary" onclick={checkConnection} disabled={checking || connecting}>
      {checking ? "Checking connection..." : "Check connection"}
    </button>
    {#if checkResult}
      <p role="status" class="check-result" class:check-error={!checkResult.ok}>{checkResult.message}</p>
    {/if}
    {#if !passkeysAvailable()}
      <p class="error" role="alert">This browser does not support passkeys. Use a current browser over HTTPS.</p>
    {/if}
    {#if error}
      <p class="error" role="alert">{error}</p>
    {/if}
    <!-- The likely step comes first and is the only prominent one. -->
    {#if paired === false}
      {@render pairingStep(true)}
      <div class="divider" aria-hidden="true"><span>Already paired</span></div>
      {@render signInStep(false)}
    {:else}
      {@render signInStep(true)}
      <div class="divider" aria-hidden="true"><span>New browser</span></div>
      {@render pairingStep(false)}
    {/if}
    {#if connecting}
      <button type="button" class="secondary" onclick={cancelRemoteConnection}>Cancel</button>
    {/if}
  </section>
</main>

<style>
  :global(*) {
    box-sizing: border-box;
  }
  :global(body) {
    margin: 0;
    font-family: Inter, "Segoe UI", system-ui, sans-serif;
    color: var(--color-text);
    background: var(--color-bg-gradient-b);
  }
  .connection-page {
    min-height: 100vh;
    min-height: 100dvh;
    display: grid;
    place-items: center;
    padding: clamp(1rem, 4vw, 3rem);
  }
  .connection-card {
    width: min(100%, 28rem);
    display: grid;
    gap: 1rem;
    padding: clamp(1.25rem, 5vw, 2.5rem);
    border: 1px solid var(--color-border);
    border-radius: 1rem;
    background: var(--color-surface);
    box-shadow: 0 1rem 3rem var(--color-shadow-strong);
  }
  .eyebrow {
    margin: 0;
    color: var(--color-accent-text);
    font-size: 0.75rem;
    font-weight: 700;
    letter-spacing: 0.12em;
    text-transform: uppercase;
  }
  h1 {
    margin: 0;
    font-size: clamp(1.75rem, 1.5rem + 1vw, 2.25rem);
  }
  .description {
    margin: 0 0 0.5rem;
    color: var(--color-text-muted);
    line-height: 1.5;
  }
  .session-ended {
    margin: 0;
    padding: 0.75rem;
    border: 1px solid var(--color-border);
    border-radius: 0.5rem;
    background: var(--color-surface-raised);
    line-height: 1.5;
  }
  .url-help {
    margin: -0.25rem 0 0;
    color: var(--color-text-muted);
    font-size: 0.875rem;
    line-height: 1.5;
  }
  .pairing {
    display: grid;
    gap: 1rem;
  }
  .connection-help,
  .check-result {
    margin: 0;
    color: var(--color-text-muted);
    line-height: 1.5;
    font-size: 0.875rem;
  }
  .check-result.check-error {
    color: var(--color-danger-text);
  }
  .connection-help a {
    color: var(--color-accent-text);
  }
  .pairing-help {
    margin: 0;
    color: var(--color-text-muted);
    line-height: 1.5;
  }
  code {
    font-family: "Cascadia Code", "SFMono-Regular", Consolas, monospace;
  }
  .divider {
    display: flex;
    align-items: center;
    gap: 0.75rem;
    color: var(--color-text-muted);
    font-size: 0.8rem;
    font-weight: 700;
    text-transform: uppercase;
  }
  .divider::before,
  .divider::after {
    content: "";
    height: 1px;
    flex: 1;
    background: var(--color-border);
  }
  label {
    display: grid;
    gap: 0.4em;
    font-weight: 600;
  }
  input {
    min-height: 2.75rem;
    width: 100%;
    padding: 0.65em 0.75em;
    border: 1px solid var(--color-border);
    border-radius: 0.5rem;
    color: var(--color-text);
    background: var(--color-surface-raised);
    font: inherit;
  }
  input.code {
    font-family: "Cascadia Code", "SFMono-Regular", Consolas, monospace;
    font-size: 0.875rem;
  }
  input:focus-visible {
    outline: 2px solid var(--color-accent);
    outline-offset: 2px;
  }
  button {
    min-height: 2.75rem;
    margin-top: 0.5rem;
    border: 0;
    border-radius: 0.5rem;
    color: var(--color-accent-contrast);
    background: var(--color-accent);
    font: inherit;
    font-weight: 700;
    cursor: pointer;
  }
  button.secondary {
    background: var(--color-surface-raised);
    color: var(--color-text);
    border: 1px solid var(--color-border);
  }
  button:disabled {
    cursor: wait;
    opacity: 0.65;
  }
  .error {
    margin: 0;
    color: var(--color-danger-text);
  }
</style>
