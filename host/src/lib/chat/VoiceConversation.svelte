<script lang="ts">
  import { onDestroy } from "svelte";
  import { cancelChatAudio, transcribeChatAudio, type CapabilityUseView, type ChatMessageView } from "$lib/api";
  import { armMicrophoneCapture } from "$lib/hostTransport";
  import { openAppPermissions } from "$lib/stores/navigation";
  import { readAloud, reading } from "$lib/stores/readAloud";
  import { closeMicrophone, openMicrophone, recordingFailure, type Clip, type Microphone } from "./recording";
  import RecordingLevel from "./RecordingLevel.svelte";
  import { converse, type VoiceControl, type VoicePhase } from "./voiceConversation";

  let { listener, language, speaker, threadId, send, onClose }: {
    /** The app that turns speech into text. */
    listener: CapabilityUseView;
    language: string;
    /** The app that reads replies aloud. */
    speaker: CapabilityUseView;
    threadId: string;
    /** Sends an ordinary message and returns its complete reply, if there is one. */
    send: (text: string) => Promise<ChatMessageView | null>;
    onClose: () => void;
  } = $props();

  let phase = $state<VoicePhase | "off" | "permission">("off");
  let note = $state("");
  let failure = $state("");
  let microphone = $state.raw<Microphone>();
  let control = $state<VoiceControl>({});
  let session: AbortController | undefined;

  function end() {
    session?.abort();
    session = undefined;
    if (microphone) closeMicrophone(microphone);
    microphone = undefined;
    control = {};
    phase = "off";
  }
  onDestroy(end);

  async function start() {
    end();
    note = "";
    failure = "";
    const current = new AbortController();
    session = current;
    phase = "permission";
    try {
      if (typeof AudioContext === "undefined") throw new Error("This browser cannot measure when you speak. Use Dictate instead.");
      microphone = await openMicrophone(current.signal, armMicrophoneCapture);
      for (const track of microphone.stream.getAudioTracks()) {
        track.addEventListener("ended", () => {
          if (session !== current) return;
          end();
          failure = "The microphone was disconnected.";
        });
      }
      const reason = await converse(microphone, {
        transcribe: (clip) => transcribe(clip, current.signal),
        answer,
        phase: (next) => { phase = next; },
        note: (text) => { note = text; },
      }, control, current.signal);
      end();
      note = reason;
    } catch (error) {
      if (current.signal.aborted) return;
      end();
      failure = recordingFailure(error).replace(/^.*?MCP tool failed: /, "");
    }
  }

  async function transcribe(clip: Clip, signal: AbortSignal): Promise<string> {
    const requestId = crypto.randomUUID();
    const cancel = () => void cancelChatAudio(requestId).catch(() => undefined);
    signal.addEventListener("abort", cancel, { once: true });
    try {
      return await transcribeChatAudio(listener.provider_app_id, requestId, { ...clip, language });
    } finally {
      signal.removeEventListener("abort", cancel);
    }
  }

  async function answer(text: string): Promise<boolean> {
    const current = session;
    const reply = await send(text);
    if (!reply || session !== current) return false;
    readAloud(speaker.provider_app_id, threadId, reply);
    return true;
  }

  function endWhenHidden() {
    if (document.visibilityState !== "hidden" || phase === "off") return;
    end();
    note = "Ended because Kestral was no longer visible.";
  }

  const asking = $derived([listener, speaker].filter((app) =>
    !app.authorizations.some((grant) => grant.condition !== "requires-approval")));

  const status = $derived.by(() => {
    switch (phase) {
      case "permission": return "Waiting for microphone permission…";
      case "hearing": return "Listening to you…";
      case "transcribing": return "Microphone paused. Turning your words into text…";
      case "answering": return "Microphone paused. Waiting for the reply…";
      default:
        return $reading?.phase === "playing" || $reading?.phase === "loading"
          ? "Microphone on. Speak to interrupt."
          : "Microphone on. Speak now.";
    }
  });
</script>

<svelte:document onvisibilitychange={endWhenHidden} />

<section class="voice" class:live={phase === "listening" || phase === "hearing"} aria-label="Voice conversation">
  {#if phase === "off"}
    <h3>Voice conversation</h3>
    {#if failure}<p role="alert">{failure}</p>{:else if note}<p role="status">{note}</p>{/if}
    <p class="terms">
      The microphone stays on until you end the conversation, leave this chat or hide Kestral. After each pause, what
      you said goes to {listener.provider_display_name} and is sent as a message. {speaker.provider_display_name} reads
      the reply aloud. Either app may process it on another computer. Kestral keeps the text, not the sound.
    </p>
    {#each asking as app}
      <p>
        {app.provider_display_name} asks for your permission every time, so you would have to answer it on the screen.
        <button type="button" onclick={() => openAppPermissions(app.provider_app_id)}>Change permission</button>
      </p>
    {/each}
    <button type="button" onclick={start}>{failure || note ? "Start again" : "Start"}</button>
    <button type="button" onclick={onClose}>Close</button>
  {:else}
    <span class="status" role="status">{status}</span>
    {#if microphone && (phase === "listening" || phase === "hearing")}
      <RecordingLevel stream={microphone.stream} words={false} />
    {/if}
    {#if phase === "hearing"}<button type="button" onclick={() => control.sendNow?.()}>Send now</button>{/if}
    <button type="button" onclick={() => { end(); onClose(); }}>End conversation</button>
    {#if note}<p role="status">{note}</p>{/if}
  {/if}
</section>

<style>
  .voice {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.5rem;
    padding: 0.5rem 0.65rem;
    border: 1px solid var(--color-border);
    border-radius: 0.75rem;
    background: var(--color-surface);
    font-size: 0.85rem;
  }
  .live {
    border-color: var(--color-accent);
  }
  .status {
    flex: 1 1 12rem;
    font-weight: 600;
  }
  button {
    min-height: 2rem;
    padding: 0 0.7rem;
    border: 1px solid var(--color-border-strong);
    border-radius: 0.5rem;
    background: var(--color-surface);
    color: var(--color-text);
    font: inherit;
    cursor: pointer;
  }
  button:hover {
    background: var(--color-surface-muted);
  }
  h3 {
    flex-basis: 100%;
    margin: 0;
    font-size: 0.95rem;
  }
  p {
    flex-basis: 100%;
    margin: 0;
    overflow-wrap: anywhere;
  }
  .terms {
    color: var(--color-text-muted);
  }
  p[role="alert"] {
    color: var(--color-danger-text);
  }
</style>
