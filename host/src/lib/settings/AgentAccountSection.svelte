<script lang="ts">
  import {
    cancelSurfaceAction,
    closeSurface,
    openSurface,
    submitAction,
    type AppManifest,
    type SurfaceBinding,
  } from "$lib/api";
  import {
    ACCOUNT_STATUS,
    CONNECT,
    DISCONNECT,
    type AgentAccountStatus,
  } from "$lib/apps/agentAccount";

  interface Props {
    manifest: AppManifest;
    surface: string;
  }

  let { manifest, surface }: Props = $props();

  const headingId = $derived(`agent-account-${manifest.app_id}`);
  const offers = $derived(new Set(manifest.capabilities.map((capability) => capability.name)));

  let status = $state<AgentAccountStatus | null>(null);
  let running = $state<string | null>(null);
  let error = $state<string | null>(null);
  let cancel = $state<(() => void) | null>(null);

  const states = {
    "signed-in": "Signed in",
    "signed-out": "Signed out",
    unknown: "Unknown",
  };
  const billing = {
    "subscription-quota": "Subscription quota",
    "paid-usage": "Paid usage",
    unknown: "Not confirmed",
  };
  const progress: Record<string, string> = {
    [ACCOUNT_STATUS]: "Checking the account...",
    [CONNECT]: "Waiting for approval, then for the sign-in in your browser...",
    [DISCONNECT]: "Waiting for approval, then signing out...",
  };

  async function run(capability: string) {
    if (running) return;
    running = capability;
    error = null;
    let binding: SurfaceBinding | null = null;
    try {
      const opened = await openSurface(manifest.app_id, surface);
      binding = opened;
      const { result } = await submitAction(
        opened,
        {
          capability: { provider: manifest.app_id, capability },
          input: {},
          data_scope: { kind: "none" },
          goal: `${capability} from Settings`,
        },
        (event) => {
          const { kind, run_id: runId } = event as { kind?: string; run_id?: string };
          if (kind !== "invocation-start" || !runId) return;
          cancel = () => {
            cancel = null;
            cancelSurfaceAction(opened, runId).catch((failure) => (error = String(failure)));
          };
        },
      );
      // The host has checked the result against its own status schema.
      if (result.kind === "completed") status = result.result as unknown as AgentAccountStatus;
      else {
        // An older status must not outlive a failed change or check.
        status = null;
        error =
          result.kind === "failed"
            ? result.error
            : result.reason === "approval-denied"
              ? "You denied the request."
              : `Kestral refused the request (${result.reason}). Review this app's permissions.`;
      }
    } catch (failure) {
      status = null;
      error = String(failure);
    } finally {
      running = null;
      cancel = null;
      if (binding) await closeSurface(binding).catch(() => {});
    }
  }
</script>

<section class="account" aria-labelledby={headingId}>
  <h4 id={headingId}>Account and billing</h4>
  <p>
    Reported by {manifest.display_name}, not verified by Kestral. The app keeps its own login;
    Kestral does not store it.
  </p>
  {#if status}
    <dl>
      <div><dt>Account</dt><dd>{states[status.state]}</dd></div>
      <div>
        <dt>Billing source</dt>
        <dd class:paid={status.billing_source === "paid-usage"}>{billing[status.billing_source]}</dd>
        {#if status.billing_detail}<dd class="detail">{status.billing_detail}</dd>{/if}
      </div>
      <div><dt>Model</dt><dd>{status.model ?? "Not reported"}</dd></div>
      {#if status.quota}<div><dt>Quota</dt><dd class="quota">{status.quota}</dd></div>{/if}
    </dl>
    {#each status.notes ?? [] as note}<p class="note">{note}</p>{/each}
  {/if}
  <div class="actions">
    <button type="button" disabled={running !== null} onclick={() => run(ACCOUNT_STATUS)}>Check status</button>
    {#if offers.has(CONNECT)}
      <button type="button" disabled={running !== null} onclick={() => run(CONNECT)}>
        {status?.state === "signed-in" ? "Reconnect" : "Connect"}
      </button>
    {/if}
    {#if offers.has(DISCONNECT)}
      <button type="button" disabled={running !== null} onclick={() => run(DISCONNECT)}>Disconnect</button>
    {/if}
    {#if running && cancel}<button type="button" onclick={cancel}>Cancel</button>{/if}
  </div>
  <p class="progress" role="status">{running ? progress[running] : ""}</p>
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</section>

<style>
  .account {
    display: grid;
    gap: 0.65rem;
    margin-top: 0.9rem;
    padding: 0.85rem;
    border: 1px solid var(--color-border);
    border-radius: 12px;
    background: var(--color-surface);
  }
  h4,
  p,
  dl,
  dd {
    margin: 0;
  }
  p,
  dt,
  .detail {
    color: var(--color-text-muted);
  }
  dl {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(100%, 14rem), 1fr));
    gap: 0.65rem 1rem;
  }
  dt {
    font-size: 0.82rem;
  }
  dd {
    overflow-wrap: anywhere;
  }
  .quota {
    white-space: pre-wrap;
  }
  .paid {
    color: var(--color-warning-text);
    font-weight: 700;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem;
  }
  button {
    min-height: 2.25rem;
    border: 1px solid var(--color-border-strong);
    border-radius: 8px;
    padding: 0.4rem 0.8rem;
    background: var(--color-surface);
    color: var(--color-text);
    cursor: pointer;
  }
  button:disabled {
    cursor: default;
    color: var(--color-text-faint);
  }
  button:focus-visible {
    outline: 2px solid var(--color-accent);
    outline-offset: 2px;
  }
  .progress:empty {
    display: none;
  }
  .error {
    color: var(--color-danger-text);
    overflow-wrap: anywhere;
  }
</style>
