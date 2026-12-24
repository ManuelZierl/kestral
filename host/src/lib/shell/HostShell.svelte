<script lang="ts">
  import { HOST_UNREACHABLE_MESSAGE, hostUnreachable } from "$lib/hostTransport";
  import type { Snippet } from "svelte";
  // Side-effect import: applies the persisted theme's CSS variables to the
  // document root before first paint. All colors below come from there.
  import "$lib/stores/theme";
  import TrustedChrome from "$lib/chrome/TrustedChrome.svelte";
  import AppSidebar from "$lib/shell/AppSidebar.svelte";
  import MainSurface from "$lib/shell/MainSurface.svelte";
  import SystemResetBanner from "$lib/shell/SystemResetBanner.svelte";
  import TopBar from "$lib/shell/TopBar.svelte";
  import type { Tab } from "$lib/stores/hostState";
  import { activeAppId } from "$lib/stores/hostState";

  interface Props {
    tab: Tab;
    error: string | null;
    /** Present only while startup bootstrap has failed and can be re-run. */
    onRetry: (() => void) | null;
    onSelectTab: (tab: Tab) => void;
    onReady: () => void;
    children: Snippet;
  }

  let { tab, error, onRetry, onSelectTab, onReady, children }: Props = $props();

  // Android resizes the page for its keyboard (`interactive-widget` in
  // app.html). iOS lays the keyboard over an unchanged page instead, so the
  // shell has to follow the part that is still visible. Browser toolbars also
  // change that part a little and are left to `dvh`; pinch zoom is ignored.
  const SMALLEST_KEYBOARD_PX = 120;
  let aboveKeyboard = $state<{ top: number; height: number } | null>(null);
  $effect(() => {
    const seen = window.visualViewport;
    if (!seen) return;
    const follow = () => {
      const covered = document.documentElement.clientHeight - seen.height;
      aboveKeyboard = seen.scale < 1.01 && covered > SMALLEST_KEYBOARD_PX
        ? { top: seen.offsetTop, height: seen.height }
        : null;
    };
    follow();
    seen.addEventListener("resize", follow);
    seen.addEventListener("scroll", follow);
    return () => {
      seen.removeEventListener("resize", follow);
      seen.removeEventListener("scroll", follow);
    };
  });
</script>

<div
  class="frame"
  style:height={aboveKeyboard ? `${aboveKeyboard.height}px` : undefined}
  style:top={aboveKeyboard ? `${aboveKeyboard.top}px` : undefined}
>
<button type="button" class="skip" onclick={() => document.querySelector<HTMLElement>("main")?.focus()}>
  Skip to content
</button>

<TrustedChrome {onReady} />

<div class="shell">
  <AppSidebar current={tab} onSelect={onSelectTab} />
  <section class="workspace">
    <TopBar {tab} />
    <SystemResetBanner />
    <MainSurface flush={tab === "apps" && $activeAppId !== null}>
      {#if $hostUnreachable}
        <div class="error" role="alert">
          <p>{HOST_UNREACHABLE_MESSAGE}</p>
        </div>
      {:else if error}
        <div class="error" role="alert">
          <p>{error}</p>
          {#if onRetry}
            <button type="button" onclick={onRetry}>Retry startup</button>
          {/if}
        </div>
      {/if}
      {@render children()}
    </MainSurface>
  </section>
</div>
</div>

<style>
  /* Border-box everywhere: "width: 100%" plus padding must never exceed
     the parent, otherwise scroll containers grow a horizontal scrollbar. */
  :global(*),
  :global(*::before),
  :global(*::after) {
    box-sizing: border-box;
  }
  :global(body) {
    margin: 0;
    font-family: Inter, "Segoe UI", system-ui, sans-serif;
    color: var(--color-text);
    background: var(--color-bg-gradient-b);
    overflow: hidden;
  }
  /* App-wide button affordances: every button reacts to hover and press,
     and disabled buttons look disabled. Component styles keep their own
     colors; these rules only layer interaction feedback on top. */
  :global(button) {
    cursor: pointer;
    transition:
      filter 120ms ease,
      transform 60ms ease,
      opacity 120ms ease;
  }
  :global(button:hover:not(:disabled)) {
    filter: brightness(0.95);
  }
  :global(button:active:not(:disabled)) {
    filter: brightness(0.9);
    transform: translateY(1px);
  }
  :global(button:disabled) {
    cursor: not-allowed;
    opacity: 0.55;
  }
  @media (prefers-reduced-motion: reduce) {
    :global(*),
    :global(*::before),
    :global(*::after) {
      animation: none !important;
      transition: none !important;
    }
  }
  /* iOS zooms the whole page into any smaller field that receives focus. */
  @media (pointer: coarse) {
    :global(input),
    :global(select),
    :global(textarea) {
      font-size: max(1rem, 1em) !important;
    }
  }
  .frame {
    position: relative;
    height: 100vh;
    /* dvh tracks the real visible height when browser UI overlays shrink
       the viewport; the vh line above is the fallback for older engines. */
    height: 100dvh;
    display: flex;
    flex-direction: column;
  }
  /* Summaries laid out as boxes lose the browser's triangle. */
  :global(summary.chevron::before) {
    content: "";
    display: inline-block;
    flex-shrink: 0;
    align-self: center;
    width: 0;
    height: 0;
    margin-right: 0.5rem;
    border-block: 0.32rem solid transparent;
    border-left: 0.55rem solid currentColor;
  }
  :global(details[open] > summary.chevron::before) {
    transform: rotate(90deg);
  }
  /* The 24px touch target floor, for controls that set no size of their own. */
  :global(:where(button, summary, select, input:not([type="checkbox"], [type="radio"]))) {
    min-block-size: 1.5rem;
    align-content: center;
  }
  :global(:where(input[type="checkbox"], input[type="radio"])) {
    width: 1.5rem;
    height: 1.5rem;
    flex-shrink: 0;
  }
  /* Controls use the interface font, not the browser's. */
  :global(:where(button, input, select, textarea)) {
    font-family: inherit;
  }
  .skip {
    position: fixed;
    top: 0.5rem;
    left: 0.5rem;
    z-index: 900;
    transform: translateY(-200%);
    border: 1px solid var(--color-border-strong);
    border-radius: 8px;
    padding: 0.5rem 0.8rem;
    background: var(--color-surface-raised);
    color: var(--color-text);
  }
  .skip:focus {
    transform: none;
  }
  .shell {
    /* Lets views compact themselves for the height left by a keyboard, on
       browsers that resize the page and on those that do not. */
    container: shell / size;
    flex: 1;
    min-height: 0;
    padding: env(safe-area-inset-top, 0) env(safe-area-inset-right, 0)
      env(safe-area-inset-bottom, 0) env(safe-area-inset-left, 0);
    display: flex;
    /* Shrinks with the window; 20rem is the WCAG 1.4.10 reflow floor
       (320 CSS px) — everything must stay usable down to here. */
    min-width: 20rem;
  }
  .workspace {
    min-width: 0;
    min-height: 0;
    flex: 1;
    display: flex;
    flex-direction: column;
  }
  .error {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.75rem;
    flex-shrink: 0;
    /* Chat pulls itself up by the page padding. */
    margin: 0 0 1.7rem;
  }
  /* In the edge-to-edge app view the banner keeps its own breathing room. */
  :global(.surface.flush) .error {
    margin: 1rem;
  }
  .error p {
    color: var(--color-danger-text);
    margin: 0;
  }
  .error button {
    border: 1px solid var(--color-danger-border);
    border-radius: 0.375rem;
    background: var(--color-danger-soft);
    color: var(--color-danger-text);
    padding: 0.375rem 0.75rem;
    font: inherit;
  }
  @media (max-width: 30em) {
    .shell {
      flex-direction: column;
    }
  }
  @media (pointer: coarse) {
    @container shell (max-height: 30em) {
      .workspace:has(:global(.composer:focus-within)) :global(.topbar) {
        display: none;
      }
    }
  }
</style>
