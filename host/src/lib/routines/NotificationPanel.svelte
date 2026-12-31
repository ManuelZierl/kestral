<script lang="ts">
  import { onMount } from "svelte";
  import { confirmAction } from "$lib/confirmAction";
  import {
    getPushStatus,
    listNoticeChannels,
    removePushDevice,
    sendTestNotice,
    type NoticeChannel,
    type PushStatus,
  } from "$lib/routinesApi";
  import { currentTab } from "$lib/stores/hostState";
  import { openAppPermissions, openAppSettings } from "$lib/stores/navigation";
  import { forgetThisBrowser, notifyThisBrowser, pushProblem, thisDevice } from "./push";
  import { localTime } from "./schedule";

  let channels = $state<NoticeChannel[]>([]);
  let push = $state<Record<string, PushStatus>>({});
  let device = $state<string | null>(null);
  let loaded = $state(false);
  let busy = $state(false);
  let message = $state<string | null>(null);
  let error = $state<string | null>(null);
  const problem = pushProblem();

  async function load() {
    try {
      channels = (await listNoticeChannels()) ?? [];
      device = await thisDevice().catch(() => null);
      for (const channel of channels) {
        if (channel.push && channel.allowed) push[channel.app_id] = await getPushStatus(channel.app_id);
      }
    } catch (failure) {
      error = String(failure).replace(/^Error: /, "");
    } finally {
      loaded = true;
    }
  }
  onMount(() => void load());

  async function act(action: () => Promise<string>) {
    if (busy) return;
    busy = true;
    message = error = null;
    try {
      message = await action();
      device = await thisDevice().catch(() => null);
    } catch (failure) {
      error = String(failure).replace(/^Error: /, "");
    } finally {
      busy = false;
    }
  }

  const start = (channel: NoticeChannel) => act(async () => {
    push[channel.app_id] = await notifyThisBrowser(channel.app_id);
    return "This browser is notified. Send a test to see whether it arrives.";
  });

  async function remove(channel: NoticeChannel, id: string, name: string) {
    if (!(await confirmAction(`Stop notifying ${name}?`))) return;
    void act(async () => {
      push[channel.app_id] = await removePushDevice(channel.app_id, id);
      if (id === device) await forgetThisBrowser();
      return `${name} is no longer notified.`;
    });
  }

  const test = (channel: NoticeChannel) => act(async () =>
    `${await sendTestNotice(channel.app_id)}. If nothing appears, check the notification settings of that device.`);
</script>

<section class="card" aria-labelledby="notifications-heading">
  <h3 id="notifications-heading">Notifications</h3>
  <p class="muted">Hear how a routine went while Kestral is closed. Choose for each routine, under <strong>Edit</strong>, what you want to hear. Approving always happens in Kestral.</p>
  {#if loaded && !error && channels.length === 0}
    <p>No installed app can send notifications. Install one, for example Push Notifications.</p>
    <div class="actions"><button type="button" onclick={() => currentTab.set("apps")}>Open Apps</button></div>
  {/if}
  {#each channels as channel (channel.app_id)}
    {@const status = push[channel.app_id]}
    <div class="channel">
      <h4>{channel.name}</h4>
      {#if !channel.allowed}
        <p>It has no permission to send for routines without asking each time.</p>
        <div class="actions"><button type="button" onclick={() => openAppPermissions("routines.notices")}>Open Permissions</button></div>
      {:else}
        {#if status}
          {#if status.devices.length}
            <ul aria-label="Notified browsers">
              {#each status.devices as entry (entry.id)}
                <li>
                  <span>{entry.name}{entry.id === device ? " (this browser)" : ""} <small class="muted">since {localTime(entry.added_at)}</small></span>
                  <button type="button" disabled={busy} aria-label={`Remove ${entry.name}`} onclick={() => void remove(channel, entry.id, entry.name)}>Remove</button>
                </li>
              {/each}
            </ul>
          {/if}
          {#if problem}<p class="muted">{problem}</p>{/if}
        {/if}
        <div class="actions">
          {#if status && !problem && !status.devices.some((entry) => entry.id === device)}
            <button type="button" class="primary" disabled={busy} onclick={() => void start(channel)}>Notify this browser</button>
          {/if}
          <button type="button" disabled={busy} onclick={() => void test(channel)}>Send a test</button>
          <button type="button" onclick={() => openAppSettings(channel.app_id, channel.name)}>Settings</button>
        </div>
      {/if}
    </div>
  {/each}
  {#if message}<p role="status">{message}</p>{/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</section>

<style>
  .card { display: grid; gap: .7rem; background: var(--color-surface); border: 1px solid var(--color-border); border-radius: .9rem; padding: 1rem; }
  h3, h4, p { margin: 0; overflow-wrap: anywhere; } h3 { font-size: 1.05rem; } h4 { font-size: .95rem; }
  .muted { color: var(--color-text-muted); }
  .channel { display: grid; gap: .6rem; border-top: 1px solid var(--color-border-subtle); padding-top: .7rem; }
  ul { list-style: none; margin: 0; padding: 0; display: grid; gap: .4rem; }
  li { display: flex; flex-wrap: wrap; justify-content: space-between; align-items: center; gap: .4rem .75rem; }
  .actions { display: flex; flex-wrap: wrap; gap: .5rem .75rem; }
  button { border: 1px solid var(--color-border-strong); border-radius: .45rem; padding: .5rem .8rem; background: var(--color-surface-raised); color: var(--color-text); font: inherit; cursor: pointer; }
  button:disabled { cursor: default; opacity: .6; }
  button.primary { background: var(--color-accent); border-color: var(--color-accent); color: var(--color-accent-contrast); }
  .error { color: var(--color-danger-text); }
</style>
