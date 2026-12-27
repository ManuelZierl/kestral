<script lang="ts">
  import {
    getSurfaceUi,
    validateExtensionContext,
    type JsonObject,
    type SurfaceUiBundle,
  } from "$lib/api";
  import AppSurfaceFrame from "$lib/surfaces/AppSurfaceFrame.svelte";
  import { apps } from "$lib/stores/apps";
  import { compareExtensionIdentity, resolveChatExtensions } from "$lib/chat/chatExtensions";
  import LoadingIndicator from "$lib/shell/LoadingIndicator.svelte";

  interface Props {
    pointName: string;
    context: JsonObject;
    /// A message has at most one active presentation surface. The single
    /// contribution is chosen by app ID, then surface name — never by the
    /// app-chosen display name — and it cannot hide its own host frame.
    single?: boolean;
    /// Show each contribution as a button in the owner's row; its card opens
    /// below on demand. The owner keeps which ones are open, because a new
    /// context remounts this slot. Frames stay mounted while closed.
    openCards?: Record<string, boolean>;
    onToggleCard?: (extensionKey: string) => void;
    /// An extension surface published slot state (untrusted, already
    /// bridge-validated as an object). Keyed by the extension's slot key so
    /// the owner can hold state per contributing app.
    onExtensionState?: (
      extensionKey: string,
      appId: string,
      appName: string,
      payload: JsonObject,
    ) => void;
    onExtensionRemoved?: (extensionKey: string) => void;
    /// Host-observed frame lifecycle per extension. `ready` is reported only
    /// after the frame's ready handshake; `error` after a failed load or hang.
    onExtensionStatus?: (extensionKey: string, status: "loading" | "ready" | "error") => void;
  }

  interface ExtensionFrameHandle {
    sendExtensionEvent: (payload: JsonObject) => void;
  }

  let { pointName, context, single = false, openCards, onToggleCard, onExtensionState, onExtensionRemoved, onExtensionStatus }: Props = $props();
  const extensions = $derived.by(() => {
    const resolved = resolveChatExtensions($apps, pointName);
    return single ? [...resolved].sort(compareExtensionIdentity).slice(0, 1) : resolved;
  });
  let bundles = $state<Record<string, SurfaceUiBundle>>({});
  let failures = $state<Record<string, string>>({});
  let frames = $state<Record<string, ExtensionFrameHandle | undefined>>({});
  let hidden = $state<Record<string, boolean>>({});
  let summaries = $state<Record<string, string>>({});
  let previousExtensionKeys = new Set<string>();
  const uid = $props.id();

  const MAX_SUMMARY = 24;
  /// Written by the app, so it is bounded plain text below the app's installed name.
  function summaryOf(payload: JsonObject): string {
    const text = payload.surface_summary;
    if (typeof text !== "string") return "";
    return [...text.replace(/[\p{C}\s]+/gu, " ").trim()].slice(0, MAX_SUMMARY).join("");
  }

  /// Route a slot-contract message to one contributing extension's frame.
  /// Returns whether a live frame was there to receive it: an extension that
  /// was disabled, uninstalled, or failed to load has no handle, and callers
  /// waiting for a reply must be able to tell that none is coming.
  export function sendExtensionEvent(extensionKey: string, payload: JsonObject): boolean {
    const frame = frames[extensionKey];
    if (!frame) return false;
    frame.sendExtensionEvent(payload);
    return true;
  }

  function handleExtensionState(
    key: string,
    appId: string,
    appName: string,
    payload: JsonObject,
  ): void {
    // A single presentation surface replaces the native rendering, so it must
    // stay visible: hiding its frame would leave the message blank.
    hidden = { ...hidden, [key]: !single && payload.surface_visible === false };
    summaries = { ...summaries, [key]: summaryOf(payload) };
    onExtensionState?.(key, appId, appName, payload);
  }

  const LOAD_ATTEMPTS = 3;
  const RETRY_DELAY_MS = 250;

  $effect(() => {
    const currentKeys = new Set(
      extensions.map(({ app, surface }) => `${app.manifest.app_id}/${surface.name}`),
    );
    for (const key of previousExtensionKeys) {
      if (!currentKeys.has(key)) onExtensionRemoved?.(key);
    }
    previousExtensionKeys = currentKeys;
  });

  function delay(milliseconds: number): Promise<void> {
    return new Promise((resolve) => setTimeout(resolve, milliseconds));
  }

  $effect(() => {
    const current = extensions;
    let cancelled = false;

    void (async () => {
      let validationFailure = "Extension context unavailable.";
      for (let attempt = 1; attempt <= LOAD_ATTEMPTS && !cancelled; attempt += 1) {
        try {
          await validateExtensionContext("chat", pointName, context);
          validationFailure = "";
          break;
        } catch (error) {
          validationFailure = String(error);
          if (attempt < LOAD_ATTEMPTS) await delay(RETRY_DELAY_MS);
        }
      }
      if (cancelled) return;
      const resolved = validationFailure
        ? current.map(({ app, surface }) => ({
            key: `${app.manifest.app_id}/${surface.name}`,
            bundle: null,
            failure: validationFailure,
          }))
        : await Promise.all(current.map(async ({ app, surface }) => {
            const key = `${app.manifest.app_id}/${surface.name}`;
            let failure = "Extension surface unavailable.";
            for (let attempt = 1; attempt <= LOAD_ATTEMPTS && !cancelled; attempt += 1) {
              try {
                const bundle = await getSurfaceUi(app.manifest.app_id, surface.name);
                if (!bundle) throw new Error("The app did not register its surface UI.");
                return { key, bundle, failure: null };
              } catch (error) {
                failure = String(error);
                if (attempt < LOAD_ATTEMPTS) await delay(RETRY_DELAY_MS);
              }
            }
            return { key, bundle: null, failure };
          }));
      if (cancelled) return;
      for (const entry of resolved) {
        if (entry.failure !== null) onExtensionStatus?.(entry.key, "error");
      }
      bundles = Object.fromEntries(
        resolved
          .filter((entry): entry is typeof entry & { bundle: SurfaceUiBundle } => entry.bundle !== null)
          .map((entry) => [entry.key, entry.bundle]),
      );
      failures = Object.fromEntries(
        resolved
          .filter((entry): entry is typeof entry & { failure: string } => entry.failure !== null)
          .map((entry) => [entry.key, entry.failure]),
      );
    })();
    return () => {
      cancelled = true;
    };
  });
</script>

{#each extensions as extension, index (`${extension.app.manifest.app_id}/${extension.surface.name}`)}
  {@const key = `${extension.app.manifest.app_id}/${extension.surface.name}`}
  {#if bundles[key]}
    {#if openCards && !hidden[key]}
      <button
        type="button"
        class="card-toggle"
        aria-expanded={openCards[key] === true}
        aria-controls={`${uid}-${index}`}
        onclick={() => onToggleCard?.(key)}
      >
        <span class="card-app">{extension.app.manifest.display_name}</span>
        <span class="card-summary">{summaries[key] || extension.surface.title}</span>
      </button>
    {/if}
    <div
      id={`${uid}-${index}`}
      class="extension-slot"
      class:compact={single}
      class:closed={openCards !== undefined && openCards[key] !== true}
      class:hidden={hidden[key] === true}
    >
      <AppSurfaceFrame
        bind:this={frames[key]}
        app={extension.app}
        surface={extension.surface}
        bundle={bundles[key]}
        extensionContext={context}
        onStatus={(status) => onExtensionStatus?.(key, status)}
        onExtensionState={(payload) => handleExtensionState(
          key,
          extension.app.manifest.app_id,
          extension.app.manifest.display_name,
          payload,
        )}
      />
    </div>
  {:else if failures[key]}
    <p class="extension-error" role="status">
      {extension.app.manifest.display_name} could not load: {failures[key]}
    </p>
  {:else}
    <div class="extension-loading">
      <LoadingIndicator size={1.25} label={`Loading ${extension.app.manifest.display_name}…`} />
    </div>
  {/if}
{/each}

<style>
  .extension-slot {
    margin-top: 0.55rem;
  }
  .extension-slot.hidden {
    display: none;
  }
  .extension-slot.compact {
    margin-top: 0;
  }
  /* A closed card keeps its frame running. Errors, notices and the host's own
     confirmation are not part of it and stay visible. */
  .extension-slot.closed :global(.surface-frame > :is(iframe, .identity, .loading)) {
    display: none;
  }
  .extension-slot.closed:not(:has(:global(:is(.app-notice, .surface-error)))) {
    position: absolute;
  }
  .card-toggle {
    min-width: 0;
    padding: 0;
    display: grid;
    gap: 0.15rem;
    border: none;
    background: none;
    color: var(--color-text);
    font: inherit;
    text-align: start;
    cursor: pointer;
  }
  .card-app,
  .card-summary {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .card-app {
    color: var(--color-text-faint);
    font-size: 0.72rem;
    font-weight: 600;
  }
  .card-summary {
    min-height: 2rem;
    padding: 0.3rem 0.6rem;
    border: 1px solid var(--color-border-hover);
    border-radius: 12px;
    background: var(--color-surface-raised);
    font-size: 0.84rem;
    line-height: 1.3rem;
  }
  .card-summary::after {
    content: " \25BE";
    color: var(--color-text-faint);
  }
  .card-toggle:hover .card-summary,
  .card-toggle[aria-expanded="true"] .card-summary {
    background: var(--color-surface-hover);
  }
  .card-toggle[aria-expanded="true"] .card-summary::after {
    content: " \25B4";
  }
  :global(.extension-slot .surface-frame) {
    margin-top: 0;
    gap: 0.35rem;
  }
  /* A chat extension is a small inline action, not a full-page app surface.
     The app's identity strip already labels it, so drop the framed box that
     otherwise strands the control in empty space. */
  :global(.extension-slot iframe) {
    border: none;
    border-radius: 0;
    background: transparent;
  }
  .extension-error {
    margin: 0.55rem 0 0;
    color: var(--color-danger-text);
    font-size: 0.82rem;
    overflow-wrap: anywhere;
  }
  .extension-loading {
    margin-top: 0.55rem;
    min-height: 2rem;
  }
</style>
