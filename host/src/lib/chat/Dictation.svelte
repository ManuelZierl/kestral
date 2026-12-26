<script lang="ts">
  import { onDestroy } from "svelte";
  import { cancelChatAudio, transcribeChatAudio, type CapabilityUseView } from "$lib/api";
  import { armMicrophoneCapture } from "$lib/hostTransport";
  import { workspaceSession } from "$lib/stores/workspace";
  import { record, type Clip } from "./recording";
  import RecordingLevel from "./RecordingLevel.svelte";

  let { providers, insert }: {
    providers: CapabilityUseView[];
    insert: (text: string) => void;
  } = $props();
  let selected = $state("");
  const provider = $derived(providers.find(item => item.provider_app_id === selected) ?? providers[0]);
  let language = $state("auto");
  let phase = $state<"idle" | "permission" | "recording" | "finishing" | "ready" | "transcribing">("idle");
  let failure = $state("");
  let failureDetail = $state("");
  let seconds = $state(0);
  let session: AbortController | undefined;
  let stop: (() => void) | undefined;
  let microphone = $state.raw<MediaStream>();
  let clip: Clip | undefined;
  let requestId: string | undefined;

  function cancel() {
    session?.abort();
    session = undefined;
    clip = undefined;
    stop = undefined;
    microphone = undefined;
    phase = "idle";
    failure = "";
    failureDetail = "";
    if (requestId) {
      void cancelChatAudio(requestId).catch(error => console.error("Could not cancel transcription", error));
      requestId = undefined;
    }
  }
  onDestroy(cancel);

  function recordingFailure(error: unknown): string {
    const name = error instanceof DOMException || error instanceof Error ? error.name : "";
    if (name === "NotAllowedError") {
      return "Microphone permission denied. Check your browser or system settings.";
    }
    // WebKitGTK reports a missing device as an unsatisfiable constraint.
    if (name === "NotFoundError" || name === "OverconstrainedError") {
      return "No microphone was found. Connect one and try again.";
    }
    // Kestral's own sentences are plain errors; everything else is the browser's.
    if (name === "Error" || name === "") return String(error).replace(/^Error: /, "");
    return "The microphone could not be used. Close other programs that use it, then try again.";
  }

  $effect(() => {
    if (phase !== "recording") return;
    seconds = 0;
    const tick = setInterval(() => seconds++, 1000);
    return () => clearInterval(tick);
  });

  async function begin() {
    cancel();
    const current = new AbortController();
    session = current;
    phase = "permission";
    try {
      const result = await record(current.signal, (finish, stream) => {
        stop = finish;
        microphone = stream;
        phase = "recording";
      }, armMicrophoneCapture);
      if (current.signal.aborted) return;
      clip = result;
      microphone = undefined;
      phase = "ready";
    } catch (error) {
      if (current.signal.aborted) return;
      cancel();
      failure = recordingFailure(error);
      if (error instanceof DOMException) failureDetail = String(error);
    }
  }

  function finish() {
    phase = "finishing";
    stop?.();
  }

  async function transcribe() {
    if (!clip || !session || phase !== "ready") return;
    const current = session;
    const workspace = workspaceSession();
    failure = "";
    failureDetail = "";
    phase = "transcribing";
    try {
      requestId = crypto.randomUUID();
      const text = await transcribeChatAudio(provider.provider_app_id, requestId, { ...clip, language });
      if (current.signal.aborted || workspace !== workspaceSession()) return;
      requestId = undefined;
      insert(text);
      cancel();
    } catch (error) {
      if (current.signal.aborted || workspace !== workspaceSession()) return;
      requestId = undefined;
      // The provider's own sentence, without the layers that carried it.
      const detail = String(error).replace(/^Error: /, "");
      failure = detail.replace(/^.*?MCP tool failed: /, "");
      failureDetail = failure === detail ? "" : detail;
      phase = "ready";
    }
  }
</script>

<div class="dictation">
  {#if phase === "idle"}
    <button type="button" onclick={begin}>Dictate</button>
  {:else if phase === "permission"}
    <span role="status">Waiting for microphone permission…</span>
  {:else if phase === "recording"}
    <span role="status">Recording</span>
    <span>{Math.floor(seconds / 60)}:{String(seconds % 60).padStart(2, "0")} · up to 2 minutes / 720 KB</span>
    <button type="button" onclick={finish}>Stop</button>
  {:else if phase === "finishing"}
    <span role="status">Finishing recording…</span>
  {:else if phase === "ready"}
    <span role="status">Recording ready</span>
    <button type="button" onclick={transcribe}>Transcribe</button>
  {:else}
    <span role="status">Transcribing…</span>
  {/if}
  {#if phase !== "idle"}
    <button type="button" onclick={cancel}>Cancel</button>
  {/if}
  <!-- After the buttons, so they stay in place when its words change. -->
  {#if phase === "recording" && microphone}<RecordingLevel stream={microphone} />{/if}
  {#if phase === "idle" || phase === "ready"}
    <select aria-label="Speech provider" value={provider?.provider_app_id}
      onchange={(event) => (selected = event.currentTarget.value)}>
      {#each providers as item}
        <option value={item.provider_app_id}>{item.provider_display_name}</option>
      {/each}
    </select>
    <select aria-label="Spoken language" bind:value={language}>
      <option value="auto">Detect language</option>
      <option value="en">English</option>
      <option value="de">German</option>
      <option value="fr">French</option>
      <option value="es">Spanish</option>
      <option value="it">Italian</option>
    </select>
  {/if}
  {#if phase === "ready"}
    <small>Transcribe sends audio to your host and {provider.provider_app_id}, which may process it remotely. {provider.description}</small>
  {/if}
  {#if failure}<span role="alert">{failure}</span>{/if}
  {#if failureDetail}<details><summary>Details</summary>{failureDetail}</details>{/if}
</div>

<style>
  .dictation {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.4rem;
    overflow-wrap: anywhere;
    margin-bottom: 0.5rem;
  }
  button, select {
    min-height: 2rem;
    max-width: 100%;
    background: var(--color-surface-raised);
    color: var(--color-text);
    border: 1px solid var(--color-border-subtle);
    border-radius: 0.375rem;
    cursor: pointer;
  }
</style>
