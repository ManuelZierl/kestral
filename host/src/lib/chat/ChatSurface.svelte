<script lang="ts">
  import { hostUnreachable } from "$lib/hostTransport";
  import { isKernelBusy } from "$lib/commandError";
  import { onDestroy, onMount, tick, untrack } from "svelte";
  import { latestRead, latestRequest } from "./latestRead";
  import {
    getChatPromptPreview,
    bindThreadIdentity,
    getThreadIdentity,
    availableCapabilitiesFor,
    type CapabilityUseView,
    type ChatCompositionReceipt,
    type ChatInjectedContext,
    getChatContext,
    type ChatContextView,
    type ChatPromptPreview,
    type ChatSearchMatch,
    type ChatMessageView,
    type ChatThreadSummary,
    type Provenance,
    type GrantCondition,
    type ThreadIdentity,
  } from "$lib/api";
  import { mostInteractiveCondition } from "$lib/apps/capabilityAccess";
  import { actionTitle } from "$lib/chrome/approvalSubjects";
  import ChatMessage from "$lib/chat/ChatMessage.svelte";
  import RecallNote from "$lib/chat/RecallNote.svelte";
  import ComposerDocuments from "$lib/chat/ComposerDocuments.svelte";
  import ComposerImages from "$lib/chat/ComposerImages.svelte";
  import { DOCUMENT_EXTENSIONS } from "$lib/chat/documents";
  import { IMAGE_TYPES, isImageFile } from "$lib/chat/images";
  import Dictation from "$lib/chat/Dictation.svelte";
  import VoiceConversation from "$lib/chat/VoiceConversation.svelte";
  import ReadAloudBar from "$lib/chat/ReadAloudBar.svelte";
  import { readAloud, reading, stopReading } from "$lib/stores/readAloud";
  import { newChatEngine, setNewChatEngine } from "$lib/stores/newChatEngine";
  import {
    attachChatReadingObserver,
    createReadingOpportunityTracker,
    type ChatReadingObserver,
    type ReadingOpportunityReport,
  } from "$lib/chat/chatReadingOpportunity";
  import {
    deriveScrollUpdate,
    getChatContentVersion,
    isNearBottomPosition,
  } from "$lib/chat/chatScroll";
  import { ChatSendOutcomeError, describeChatActionError } from "$lib/chat/chatThreadsModel";
  import { incompleteReplyNote, isCutOffNote, isIncompleteReplyNote } from "$lib/chat/partialReply";
  import { currentTab, records } from "$lib/stores/hostState";
  import ChatExtensionSlot from "$lib/chat/ChatExtensionSlot.svelte";
  import KestralMark from "$lib/shell/KestralMark.svelte";
  import { hostInitialized, refreshHost } from "$lib/stores/hostState";
  import { workspaceSession } from "$lib/stores/workspace";
  import { configureTabDrafts, keepTabDrafts, tabDraftError, tabDraftsAvailable } from "$lib/stores/tabDrafts";
  import { pendingChromeRequests } from "$lib/stores/chromeState";
  import { apps } from "$lib/stores/apps";
  import { appConfigEntry, hostConfig } from "$lib/stores/config";
  import { openAppPermissions, openAppSettings, openUsage } from "$lib/stores/navigation";
  import { grantsRevision } from "$lib/stores/grants";
  import { omissionText, SOURCE_NAMES } from "$lib/chat/import/origin";
  import ConversationContext from "$lib/chat/ConversationContext.svelte";
  import LongChatNote from "$lib/chat/LongChatNote.svelte";
  import { tooLongText } from "$lib/chat/longChats";
  import { budgetText, profileName } from "$lib/usage/usageModel";
  import { foldText } from "$lib/textFold";
  import ChatSearchResults from "$lib/chat/ChatSearchResults.svelte";
  import { clearSearchMarks, markWords } from "$lib/chat/searchMarks";
  import ModelAccessBadge from "$lib/identities/ModelAccessBadge.svelte";
  import { modelAccessCopy } from "$lib/identities/modelAccess";
  import { identities, refreshIdentities } from "$lib/stores/identities";
  import {
    activeChatThread,
    chatDrafts,
    changeHistory,
    chatSendNotices,
    chatThreads,
    cancelMessageForActiveThread,
    createNewChatThread,
    clearChatDraft,
    cancelAndDeleteChatThread,
    chatSendStartedAt,
    deleteExistingChatThread,
    followOpenReply,
    renameExistingChatThread,
    restoreMessageAttachments,
    removeChatContributionFromThread,
    selectChatAgentEngine,
    selectModelProfile,
    selectAssistantProfile,
    selectChatThread,
    setChatDraft,
    setChatDraftText,
    sendMessageAgain,
    sendMessageToActiveThread,
    sendingChatThreadIds,
    streamingChatReplies,
  } from "$lib/stores/chatThreads";
  import { attachDocuments, readingThreadIds } from "$lib/stores/documentUploads";
  import { attachImages, uploadingThreadIds } from "$lib/stores/imageUploads";
  import { CONDITION_NAMES } from "$lib/chrome/approvalLanguage";

  let optionsOpen = $state(false);
  let log = $state<HTMLElement | null>(null);
  let composer = $state<HTMLTextAreaElement | null>(null);
  /** App cards opened from the message box, kept while a thread's revisions remount them. */
  let openCards = $state<Record<string, boolean>>({});
  const toggleCard = (key: string) => { openCards = { ...openCards, [key]: !openCards[key] }; };
  let renamingThreadId = $state<string | null>(null);
  let renameDraft = $state("");
  let renameInput = $state<HTMLInputElement | null>(null);
  let deleteConfirmThreadId = $state<string | null>(null);
  let threadActionError = $state<string | null>(null);
  let sendError = $state<string | null>(null);
  /** The identity whose permissions may explain `sendError`. */
  let sendErrorIdentity = $state<string | null>(null);
  let availableTools = $state<CapabilityUseView[]>([]);
  let speechProviders = $state<CapabilityUseView[]>([]);
  /** The app that reads messages aloud. */
  let voiceProvider = $state<CapabilityUseView>();
  /** The voice conversation that is open in this chat. */
  let talking = $state<{ threadId: string; listener: CapabilityUseView; language: string } | null>(null);
  let toolsError = $state<string | null>(null);
  let toolsOpen = $state(false);
  let modelContextOpen = $state(false);
  let threadListOpen = $state(false);
  let userPinnedToBottom = true;
  let hasUnreadBelow = $state(false);
  let lastThreadId: string | null = null;
  let lastMessageCount = 0;
  let lastContentVersion = "";
  let forceScrollToBottom = false;
  // Only the newest scroll request may move the log once the DOM settles.
  const scrollRequest = latestRequest();
  // One observation controller for the whole log — not one per message and not
  // one per extension frame. It stays idle until a message asks for it.
  interface ReadingRegion {
    element: HTMLElement;
    deliver: (report: ReadingOpportunityReport) => void;
  }
  const readingRegions = new Map<string, ReadingRegion>();
  const readingRequests = new Set<string>();
  let readingObserver: ChatReadingObserver | null = null;
  const readingTracker = createReadingOpportunityTracker({
    onReport: (report) => readingRegions.get(report.messageId)?.deliver(report),
  });
  const readingObservation = {
    register(
      messageId: string,
      element: HTMLElement,
      deliver: (report: ReadingOpportunityReport) => void,
    ): void {
      readingRegions.set(messageId, { element, deliver });
      readingObserver?.register(messageId, element);
    },
    unregister(messageId: string): void {
      readingRegions.delete(messageId);
      readingRequests.delete(messageId);
      readingObserver?.unregister(messageId);
    },
    setRequested(messageId: string, requested: boolean): void {
      if (requested) readingRequests.add(messageId);
      else readingRequests.delete(messageId);
      readingObserver?.refresh();
    },
  };
  let promptPreview = $state<ChatPromptPreview | null>(null);
  /** How the next request of the open thread is put together. */
  let chatContext = $state<{ threadId: string; view: ChatContextView } | null>(null);
  let promptPreviewError = $state<string | null>(null);
  let promptPreviewStatus = $state<"idle" | "loading" | "error" | "ready">("idle");
  const promptPreviewRequest = latestRequest();
  let availableProfiles = $state<import("$lib/api").ChatProfileView[]>([]);
  let availableModelProfiles = $state<import("$lib/api").ChatModelProfileView[]>([]);
  let availableAgentEngines = $state<import("$lib/api").ChatAgentEngineView[]>([]);
  let agentEnginesLoaded = $state(false);
  let chatChoicesError = $state<string | null>(null);
  const choices = latestRead(readChoices);
  const tools = latestRead(readTools);
  const loadChatChoices = choices.load;
  const loadAvailableTools = tools.load;
  // The tools step belongs to the newest configuration load only.
  const configuration = latestRequest();
  function invalidateConfiguration() {
    configuration.invalidate();
    choices.invalidate();
    tools.invalidate();
  }
  // Leaving the chat ends it, so there is never a voice without its controls.
  onDestroy(stopReading);
  $effect(() => {
    if ($reading && $reading.threadId !== $activeChatThread?.id) stopReading();
    if (talking && talking.threadId !== $activeChatThread?.id) talking = null;
  });

  onDestroy(() => {
    invalidateConfiguration();
    promptPreviewRequest.invalidate();
    threadIdentityRequest.invalidate();
    scrollRequest.invalidate();
  });
  let identityError = $state<string | null>(null);
  let threadIdentity = $state<(ThreadIdentity & { thread_id: string }) | null>(null);
  const threadIdentityRequest = latestRequest();
  let selectedAssistantProfile = $derived($activeChatThread?.assistant_profile_ref ?? "standard");
  const usableProfiles = $derived(availableProfiles.filter((profile) => profile.availability === "available"));
  const usableModelProfiles = $derived(availableModelProfiles.filter((profile) => profile.available));
  const usableAgentEngines = $derived(availableAgentEngines.filter((engine) => engine.available));
  // A selected engine that cannot run: say so before the send, not after it.
  const unavailableEngine = $derived.by(() => {
    const ref = $activeChatThread?.chat_agent_engine_ref;
    if (!ref || !agentEnginesLoaded || usableAgentEngines.some((engine) => engine.app_id === ref)) return null;
    const known = availableAgentEngines.find((engine) => engine.app_id === ref);
    return { name: known?.display_name ?? ref, reason: known?.availability_reason ?? "It is disabled or no longer installed." };
  });
  let defaultEngine = $state<string | null>(null);
  const threadEngine = $derived($activeChatThread?.chat_agent_engine_ref ?? null);
  $effect(() => {
    if (usableAgentEngines.length > 0) defaultEngine = newChatEngine();
  });

  function handleDefaultEngineChange(event: Event) {
    const checked = (event.currentTarget as HTMLInputElement).checked;
    defaultEngine = checked ? threadEngine : null;
    setNewChatEngine(defaultEngine);
  }

  // Name the engine that was sent the message, from the receipt the host stored with it.
  function replyAuthor(messages: ChatMessageView[], index: number): string | null {
    if (messages[index]?.role !== "assistant") return null;
    if (messages[index].imported && $activeChatThread?.imported) return SOURCE_NAMES[$activeChatThread.imported.source];
    for (let previous = index - 1; previous >= 0; previous -= 1) {
      if (messages[previous].role !== "user") continue;
      const appId = receiptFor(messages[previous])?.agent_engine_ref?.split("/")[0];
      if (!appId) return null;
      return $apps.find((app) => app.manifest.app_id === appId)?.manifest.display_name ?? appId;
    }
    return null;
  }
  const selectedModelProfile = $derived.by(() => {
    const receipt = $activeChatThread?.model_profile_receipt;
    if (!receipt) return null;
    return availableModelProfiles.find((profile) =>
      profile.source_app_id === receipt.source_app_id && profile.profile_id === receipt.profile_id
    ) ?? null;
  });
  const selectedModelProfileIsCurrent = $derived(
    !!selectedModelProfile
      && selectedModelProfile.available
      && selectedModelProfile.profile_digest === $activeChatThread?.model_profile_receipt?.profile_digest,
  );
  const activeTools = $derived.by(() => {
    const receipt = $activeChatThread?.model_profile_receipt;
    // A model profile narrows Chat's tools only; an identity pins its own model.
    if ($activeChatThread?.identity_id || !receipt || !selectedModelProfileIsCurrent) return availableTools;
    const allowed = new Set(receipt.tool_refs);
    return availableTools.filter((tool) => allowed.has(`${tool.provider_app_id}/${tool.capability}`));
  });

  const toolGroups = $derived.by(() => {
    const groups = new Map<
      string,
      {
        id: string;
        name: string;
        tools: { capability: string; title: string; description: string; grantCondition: GrantCondition }[];
      }
    >();
    for (const tool of activeTools) {
      // Chat calls these itself; they are never offered to the model as tools.
      if (tool.capability === "llm.generate" || tool.capability === "agent.run") continue;
      const group = groups.get(tool.provider_app_id) ?? {
        id: tool.provider_app_id,
        name: tool.provider_display_name,
        tools: [] as {
          capability: string;
          title: string;
          description: string;
          grantCondition: GrantCondition;
        }[],
      };
      group.tools.push({
        capability: tool.capability,
        title: actionTitle({ provider: tool.provider_app_id, capability: tool.capability }),
        description: tool.description,
        grantCondition: mostInteractiveCondition(tool),
      });
      groups.set(tool.provider_app_id, group);
    }
    return Array.from(groups.values())
      .map((group) => ({
        ...group,
        tools: [...group.tools].sort((left, right) => left.title.localeCompare(right.title)),
      }))
      .sort((left, right) => left.name.localeCompare(right.name));
  });
  const waitingForApproval = $derived($pendingChromeRequests > 0);
  /** Recalled memories have their own note above. */
  const hasStoredContext = (receipt: ChatCompositionReceipt) =>
    receipt.injected_context?.entries.some((entry) => !entry.item_id.startsWith("recall:")) ?? false;
  // The host sends stored context only while the app that wrote it is unchanged.
  const contextIsStale = (context: ChatInjectedContext) =>
    $apps.find((app) => app.manifest.app_id === context.source_app_id)?.content_hash !==
    context.source_app_content_hash;
  const chatInstalled = $derived($apps.some((app) => app.manifest.app_id === "chat"));
  const modelProviderConfigured = $derived(
    $activeChatThread?.identity_id != null
      || $hostConfig?.host.default_llm_profile != null
      || selectedModelProfileIsCurrent,
  );
  const showMetadata = $derived(appConfigEntry($hostConfig, "chat").settings.show_metadata === true);
  const showThinking = $derived(appConfigEntry($hostConfig, "chat").settings.show_thinking === true);
  // The header speaks about THIS conversation; runs in other threads are
  // marked in the thread list instead.
  const activeThreadWorking = $derived(
    $activeChatThread !== null && $sendingChatThreadIds.has($activeChatThread.id),
  );
  // Tell assistive technology when a reply has arrived; the conversation
  // itself is not live, or every streamed word would be read out.
  let replyAnnouncement = $state("");
  let workingThreadId: string | null = null;
  $effect(() => {
    const thread = $activeChatThread;
    const working = activeThreadWorking;
    if (working) {
      workingThreadId = thread?.id ?? null;
      replyAnnouncement = "";
    } else if (workingThreadId !== null) {
      const last = thread?.id === workingThreadId ? thread.messages.at(-1) : undefined;
      workingThreadId = null;
      if (last?.role === "assistant" && (last.status ?? "completed") === "completed") {
        replyAnnouncement = `Reply finished. ${last.text.slice(0, 300)}`;
      }
    }
  });

  // One indicator for a running reply: what it is waiting for and how long.
  let now = $state(Date.now());
  $effect(() => {
    if (!activeThreadWorking) return;
    now = Date.now();
    const timer = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(timer);
  });
  const elapsed = $derived.by(() => {
    const started = $activeChatThread ? chatSendStartedAt.get($activeChatThread.id) : undefined;
    if (!activeThreadWorking || started === undefined) return "";
    const seconds = Math.max(0, Math.floor((now - started) / 1000));
    return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
  });
  const isEmpty = $derived(!$activeChatThread || $activeChatThread.messages.length === 0);
  const streamingReply = $derived(
    $activeChatThread ? ($streamingChatReplies.get($activeChatThread.id) ?? null) : null,
  );
  const replyPhase = $derived(
    waitingForApproval
      ? "Waiting for approval"
      : streamingReply?.summarizing && !streamingReply.text
        ? "Summarizing earlier messages"
      : streamingReply?.workingApp
        ? `Using ${appName(streamingReply.workingApp)}`
      : streamingReply?.text
        ? "Writing the reply"
        : streamingReply?.reasoning
          ? "Thinking"
          : "Waiting for the reply",
  );
  // Opening a conversation takes a moment on a phone. Text typed meanwhile
  // belongs to the one being opened, not to the one still on screen.
  let opening = $state(0);
  let earlyText = $state("");
  const composerThreadId = $derived(opening > 0 ? undefined : $activeChatThread?.id);
  const activeDraft = $derived(
    composerThreadId
      ? ($chatDrafts.get(composerThreadId) ?? { text: "", contributions: [] })
      : { text: earlyText, contributions: [] },
  );
  $effect(() => {
    const threadId = composerThreadId;
    if (!threadId || earlyText === "") return;
    const stored = untrack(() => $chatDrafts.get(threadId)?.text);
    setChatDraftText(threadId, [stored, earlyText].filter(Boolean).join("\n\n"));
    earlyText = "";
  });

  // Chat is only mounted while it is the active destination, so the component's
  // own lifetime is the "is the user in Chat" gate. Leaving the tab tears this
  // down, which finalizes every open observation session.
  $effect(() => {
    const root = log;
    if (!root) return;
    readingObserver = attachChatReadingObserver({
      root,
      tracker: readingTracker,
      isRequested: (messageId) => readingRequests.has(messageId),
      isActive: () => true,
    });
    // Messages that mounted before the log element existed still need the
    // observer to start watching them.
    for (const [messageId, region] of readingRegions) {
      readingObserver.register(messageId, region.element);
    }
    return () => {
      readingObserver?.destroy();
      readingObserver = null;
    };
  });

  // Switching threads ends observation of the responses that are going away;
  // their unflushed interval is reported before the elements unmount.
  $effect(() => {
    const threadId = $activeChatThread?.id ?? null;
    return () => {
      if (threadId !== null) readingTracker.flush(true);
    };
  });

  $effect(() => {
    const thread = $activeChatThread;
    const threadId = thread?.id ?? null;
    const messages = thread?.messages ?? [];
    const messageCount = messages.length;
    // Fold the in-flight streaming reply into the content version so this
    // effect re-runs (and keeps the view pinned to the bottom) as the
    // assistant's answer grows — not only when the finalized message lands.
    const streaming = threadId ? $streamingChatReplies.get(threadId) : null;
    const contentVersion =
      getChatContentVersion(messages) +
      (streaming ? `|streaming:${streaming.text.length}:${streaming.reasoning.length}` : "");
    const decision = deriveScrollUpdate({
      currentThreadId: threadId,
      lastThreadId,
      messageCount,
      lastMessageCount,
      contentVersion,
      lastContentVersion,
      userPinnedToBottom,
      hasUnreadBelow,
      forceScrollToBottom,
    });

    lastThreadId = threadId;
    lastMessageCount = messageCount;
    lastContentVersion = contentVersion;
    forceScrollToBottom = false;
    hasUnreadBelow = decision.hasUnreadBelow;

    if (!threadId) {
      userPinnedToBottom = true;
      return;
    }

    if (decision.shouldScrollToBottom) {
      void scrollToBottom();
    }
  });

  // A reply's actions (remedies, "View activity in System") depend on the
  // ledger and appear after the reply itself. A reader who was at the end stays
  // there; one who scrolled up is left alone.
  $effect(() => {
    $records;
    if (untrack(() => userPinnedToBottom)) void scrollToBottom();
  });

  // What failed while the host was away is loaded again once it answers. The
  // connection status says why meanwhile.
  $effect(() => {
    if (!$hostUnreachable) return;
    return () => {
      identityError = null;
      void refreshIdentities().catch((failure) => (identityError = String(failure)));
      void loadChatConfiguration();
    };
  });

  $effect(() => {
    renamingThreadId;
    renameInput?.focus();
    renameInput?.select();
  });

  onMount(() => {
    resizeComposer();
    if (activeDraft.contributions.length > 0) composer?.focus();
  });

  $effect(() => {
    $grantsRevision;
    void refreshIdentities().catch((failure) => (identityError = String(failure)));
  });

  $effect(() => {
    // Everything that can change who sends next, or which models it reaches.
    $grantsRevision;
    $hostConfig;
    $identities;
    $activeChatThread?.identity_id;
    $activeChatThread?.model_profile_receipt;
    void loadThreadIdentity($activeChatThread?.id);
  });

  $effect(() => {
    activeDraft.text;
    activeDraft.contributions;
    resizeComposer();
  });

  $effect(() => {
    $grantsRevision;
    $hostConfig;
    // An identity-bound thread lists its identity's tools, not Chat's.
    $activeChatThread?.identity_id;
    const installed = $apps.some((app) => app.manifest.app_id === "chat");
    if ($hostInitialized && installed) {
      void loadChatConfiguration();
    } else {
      availableTools = [];
      speechProviders = [];
      voiceProvider = undefined;
      availableProfiles = [];
      availableModelProfiles = [];
      availableAgentEngines = [];
      agentEnginesLoaded = false;
      toolsError = null;
      chatChoicesError = null;
      invalidateConfiguration();
    }
  });

  // The inputs of the prompt preview, compared by value: host polling publishes
  // new but equal objects, which must not count as a change.
  const promptInputs = $derived(JSON.stringify([
    $activeChatThread?.id,
    $activeChatThread?.revision,
    $grantsRevision,
    $hostConfig,
  ]));

  $effect(() => {
    promptInputs;
    // Loading reads and writes its own state; only the inputs above may
    // trigger it, or it would restart itself forever.
    if (modelContextOpen) untrack(() => void loadPromptPreview());
  });

  $effect(() => {
    promptInputs;
    const thread = untrack(() => $activeChatThread);
    if (!thread?.messages.length || activeThreadWorking) return;
    let current = true;
    getChatContext(thread.id).then(
      (view) => { if (current) chatContext = { threadId: thread.id, view }; },
      // Only this overview is missing; the host fits the request in any case.
      (error) => console.error("Could not read the size of the conversation", error),
    );
    return () => { current = false; };
  });
  const context = $derived(chatContext && chatContext.threadId === $activeChatThread?.id ? chatContext.view : null);
  const pinnedMessages = $derived(new Set($activeChatThread?.history?.pinned));

  async function togglePin(messageId: string) {
    if (!$activeChatThread) return;
    pinError = "";
    try {
      await changeHistory($activeChatThread.id, { kind: pinnedMessages.has(messageId) ? "unpin" : "pin", message_id: messageId });
    } catch (error) {
      pinError = String(error);
    }
  }
  let pinError = $state("");
  const budgetNote = $derived.by(() => {
    if (!context?.budget) return null;
    const { level, text } = budgetText(context.budget);
    return level === "ok" ? null : `Budget for ${profileName(context.budget.profile)}: ${text}`;
  });
  const tooLong = $derived(tooLongText(activeDraft.text, context));

  function showModelContext() {
    modelContextOpen = true;
    toolsOpen = false;
    void tick().then(() => document.getElementById("chat-model-context-inspector")?.focus());
  }

  async function loadChatConfiguration() {
    const current = configuration.begin();
    await loadChatChoices();
    if (current()) await loadAvailableTools();
  }

  const activeIdentity = $derived(
    $identities.find((identity) => identity.id === $activeChatThread?.identity_id) ?? null,
  );
  // Never label one thread with the answer for another, or for an older binding.
  const shownIdentity = $derived(
    threadIdentity
      && threadIdentity.thread_id === $activeChatThread?.id
      && threadIdentity.identity_id === ($activeChatThread?.identity_id ?? null)
      ? threadIdentity
      : null,
  );
  const identityDeleted = $derived(shownIdentity !== null && shownIdentity.display_name === null);

  async function loadThreadIdentity(threadId: string | undefined) {
    const current = threadIdentityRequest.begin();
    if (!threadId) return;
    try {
      const next = await retryKernelBusy(() => getThreadIdentity(threadId), current);
      if (current()) threadIdentity = { ...next, thread_id: threadId };
    } catch (failure) {
      if (!current()) return;
      // An old label may no longer be true, so show none.
      threadIdentity = null;
      console.error(failure);
    }
  }

  async function bindIdentity(identityId: string) {
    const thread = $activeChatThread;
    if (!thread || thread.messages.length > 0) return;
    identityError = null;
    try {
      await bindThreadIdentity(thread.id, identityId);
      await selectChatThread(thread.id);
      await refreshIdentities();
    } catch (failure) {
      identityError = String(failure);
    }
  }

  function appName(appId: string): string {
    return $apps.find((app) => app.manifest.app_id === appId)?.manifest.display_name ?? appId;
  }

  /// The principal this thread acts as: its named identity, or ordinary Chat.
  function threadPrincipal() {
    return $activeChatThread?.identity_id ?? "chat";
  }

  async function readTools(current: () => boolean) {
    const holder = threadPrincipal();
    try {
      const result = identityDeleted
        ? []
        : await retryKernelBusy(() => availableCapabilitiesFor(holder), current);
      // Dictation is a composer operation that always runs as Chat, even in a
      // thread bound to an identity.
      const chatTools =
        holder === "chat" ? result : await retryKernelBusy(() => availableCapabilitiesFor("chat"), current);
      if (!current() || holder !== threadPrincipal()) return;
      const speech = (capability: string) => chatTools.filter(tool => tool.capability === capability &&
        tool.authorizations.some(grant => grant.data_scope.kind === "none"));
      speechProviders = speech("speech.transcribe");
      voiceProvider = speech("speech.synthesize")[0];
      availableTools = result.filter(tool => !["speech.transcribe", "speech.synthesize"].includes(tool.capability));
      toolsError = null;
    } catch (error) {
      if (!current()) return;
      console.error(error);
      toolsError = "Couldn't load the tool list. Try again.";
    }
  }

  async function loadPromptPreview() {
    const threadId = $activeChatThread?.id;
    const current = promptPreviewRequest.begin();
    promptPreviewStatus = "loading";
    promptPreviewError = null;
    promptPreview = null;
    try {
      const preview = await getChatPromptPreview(undefined, threadId);
      if (!current()) return;
      promptPreview = preview;
      promptPreviewStatus = "ready";
    } catch (error) {
      if (!current()) return;
      promptPreview = null;
      promptPreviewStatus = "error";
      promptPreviewError = String(error);
    }
  }

  async function readChoices(current: () => boolean) {
    const api = await import("$lib/api");
    if (!current()) return;
    const profiles = await settled(() => retryKernelBusy(api.listChatProfiles, current));
    if (!current()) return;
    const modelProfiles = await settled(() => retryKernelBusy(api.listChatModelProfiles, current));
    if (!current()) return;
    const engines = await settled(() => retryKernelBusy(api.listChatAgentEngines, current));
    if (!current()) return;
    if (profiles.status === "fulfilled") availableProfiles = profiles.value;
    if (modelProfiles.status === "fulfilled") availableModelProfiles = modelProfiles.value;
    if (engines.status === "fulfilled") {
      availableAgentEngines = engines.value;
      agentEnginesLoaded = true;
    }
    const failures = [profiles, modelProfiles, engines]
      .filter((result): result is PromiseRejectedResult => result.status === "rejected");
    for (const failure of failures) console.error(failure.reason);
    chatChoicesError = failures.length > 0 ? "Couldn't load all Chat choices. Try again." : null;
  }

  async function settled<T>(operation: () => Promise<T>): Promise<PromiseSettledResult<T>> {
    try {
      return { status: "fulfilled", value: await operation() };
    } catch (reason) {
      return { status: "rejected", reason };
    }
  }

  async function retryKernelBusy<T>(operation: () => Promise<T>, current: () => boolean): Promise<T> {
    for (let attempt = 1; ; attempt += 1) {
      try {
        return await operation();
      } catch (error) {
        if (attempt >= 3 || !isKernelBusy(error)) throw error;
        await new Promise((resolve) => setTimeout(resolve, 250));
        if (!current()) throw error;
      }
    }
  }

  const lastUserMessageIndex = $derived(
    ($activeChatThread?.messages ?? []).findLastIndex((message) => message.role === "user"),
  );

  // One panel at a time, so the conversation stays on screen.
  function toggleTools() {
    toolsOpen = !toolsOpen;
    modelContextOpen = false;
    if (toolsOpen) void loadAvailableTools();
  }

  function toggleModelContext() {
    modelContextOpen = !modelContextOpen;
    toolsOpen = false;
  }

  function closePanelOnEscape(event: KeyboardEvent) {
    // A trusted prompt, the rename field and dictation handle their own Escape.
    if (event.key !== "Escape" || event.defaultPrevented || $pendingChromeRequests > 0) return;
    if (!toolsOpen && !modelContextOpen) return;
    if (event.target instanceof HTMLInputElement) return;
    const panel = toolsOpen ? "chat-tools-inspector" : "chat-model-context-inspector";
    toolsOpen = modelContextOpen = false;
    document.querySelector<HTMLButtonElement>(`[aria-controls="${panel}"]`)?.focus();
  }

  function firstSentence(text: string): string {
    return text.trim().split(/(?<=\.)\s+/)[0];
  }

  function localTime(iso: string): string {
    const time = new Date(iso);
    return Number.isNaN(time.getTime()) ? iso : time.toLocaleString();
  }

  async function sendCurrentMessage() {
    const threadId = composerThreadId;
    // Gate on this specific thread being in flight, not a component-wide flag —
    // otherwise a slow reply in one thread would block sending in every other.
    if (!threadId || $sendingChatThreadIds.has(threadId) || !chatInstalled || identityDeleted) return;
    const submittedDraft = activeDraft;
    if (composerIsEmpty || imagesBlocked || filesPending(threadId)) return;
    forceScrollToBottom = true;
    sendError = null;
    sendErrorIdentity = null;
    // Clear before the await: the user may already be typing the next
    // message while the assistant works, and that text must survive.
    clearChatDraft(threadId);
    deleteConfirmThreadId = null;
    const session = workspaceSession();
    try {
      await sendMessageToActiveThread(submittedDraft.text);
    } catch (error) {
      if (session !== workspaceSession()) return;
      const currentDraft = $chatDrafts.get(threadId);
      setChatDraft(threadId, {
        text: [submittedDraft.text, currentDraft?.text ?? ""].filter((text) => text !== "").join("\n\n"),
        contributions: [...submittedDraft.contributions, ...(currentDraft?.contributions ?? [])],
      });
      forceScrollToBottom = false;
      // Its thread shows what became of the message.
      if (!(error instanceof ChatSendOutcomeError)) {
        showSendError(threadId, error);
      }
      console.error(error);
    } finally {
      if (session === workspaceSession()) await refreshHost();
    }
  }

  function showSendError(threadId: string, error: unknown) {
    sendError = describeChatActionError("send", error);
    if ($activeChatThread?.id !== threadId || !$activeChatThread.identity_id) return;
    sendErrorIdentity = $activeChatThread.identity_id;
    sendError += " If it keeps failing, check this identity's permissions.";
  }

  async function sendAgain(text: string) {
    const threadId = $activeChatThread?.id;
    if (!threadId || $sendingChatThreadIds.has(threadId) || !chatInstalled) return;
    forceScrollToBottom = true;
    sendError = null;
    sendErrorIdentity = null;
    const session = workspaceSession();
    try {
      await sendMessageAgain(text);
    } catch (error) {
      if (session !== workspaceSession()) return;
      if (error instanceof ChatSendOutcomeError) {
        const draft = $chatDrafts.get(threadId)?.text;
        setChatDraftText(threadId, [text, draft].filter(Boolean).join("\n\n"));
      } else {
        showSendError(threadId, error);
      }
      console.error(error);
    } finally {
      if (session === workspaceSession()) await refreshHost();
    }
  }

  /** Send what the owner said. Words that could not be sent end up in the message box. */
  async function sendSpoken(text: string): Promise<ChatMessageView | null> {
    const threadId = $activeChatThread?.id;
    if (!threadId || $sendingChatThreadIds.has(threadId) || imagesBlocked || filesPending(threadId)) {
      insertTranscript(text);
      return null;
    }
    const before = $activeChatThread?.messages.at(-1)?.id;
    await sendAgain(text);
    const reply = $activeChatThread?.id === threadId ? $activeChatThread.messages.at(-1) : undefined;
    return reply && reply.id !== before && reply.role === "assistant" && reply.status === "completed" ? reply : null;
  }

  /** Send a message of this conversation again, with the attachments it had. */
  async function resend(message: ChatMessageView | undefined) {
    const thread = $activeChatThread;
    if (!thread || !message) return;
    if (message.attachments?.length && !(await restoreAttachments(thread.id, message))) return;
    await sendAgain(message.text);
  }

  async function restoreAttachments(threadId: string, message: ChatMessageView): Promise<boolean> {
    try {
      await restoreMessageAttachments(threadId, message);
      return true;
    } catch (error) {
      sendError = `The attachments of that message could not be attached again. ${String(error)}`;
      return false;
    }
  }

  let fileInput = $state<HTMLInputElement | null>(null);
  let imagesBlocked = $state(false);
  let draggingFiles = $state(false);
  const filesPending = (threadId: string) => $uploadingThreadIds.has(threadId) || $readingThreadIds.has(threadId);
  const composerIsEmpty = $derived(
    activeDraft.text.trim() === ""
      && activeDraft.contributions.length === 0
      && !(composerThreadId && $activeChatThread?.draft_attachments?.length),
  );

  function attachFiles(files: File[]) {
    const threadId = composerThreadId;
    if (!threadId || files.length === 0) return;
    void attachImages(threadId, files.filter(isImageFile));
    void attachDocuments(threadId, files.filter((file) => !isImageFile(file)));
    composer?.focus();
  }

  function pasteFiles(event: ClipboardEvent) {
    const files = [...(event.clipboardData?.files ?? [])];
    // Copied text can come with a picture of itself.
    if (files.length === 0 || event.clipboardData?.types.includes("text/plain")) return;
    event.preventDefault();
    attachFiles(files);
  }

  function dragFiles(event: DragEvent) {
    if (!event.dataTransfer?.types.includes("Files")) return;
    event.preventDefault();
    draggingFiles = event.type === "dragover";
    if (event.type === "drop") attachFiles([...event.dataTransfer.files]);
  }

  async function editLastMessage() {
    const thread = $activeChatThread;
    const message = thread?.messages[lastUserMessageIndex];
    if (!thread || !message) return;
    if (message.attachments?.length && !(await restoreAttachments(thread.id, message))) return;
    // What is already typed stays, after the message being edited.
    updateDraftText([message.text, activeDraft.text].filter((text) => text !== "").join("\n\n"));
    composer?.focus();
  }

  function retryLastMessage() {
    void resend($activeChatThread?.messages[lastUserMessageIndex]);
  }

  /** Whether the reply at `index` ends the conversation by failing or being cancelled. */
  function isUnfinishedReply(messages: ChatMessageView[], index: number, hasNote: boolean): boolean {
    const message = messages[index];
    return message.role === "assistant"
      && (message.status === "failed" || message.status === "cancelled")
      && index + (hasNote ? 1 : 0) === messages.length - 1
      && lastUserMessageIndex >= 0;
  }

  async function retryWithPlainLlm() {
    const thread = $activeChatThread;
    const message = thread?.messages[lastUserMessageIndex];
    if (!thread || !message) return;
    try {
      await selectChatAgentEngine(thread.id, null);
    } catch (error) {
      sendError = describeChatActionError("engine", error);
      console.error(error);
      return;
    }
    await resend(message);
  }

  async function send(event: SubmitEvent) {
    event.preventDefault();
    await sendCurrentMessage();
  }

  function isNearBottom(log: HTMLElement): boolean {
    return isNearBottomPosition({
      scrollTop: log.scrollTop,
      scrollHeight: log.scrollHeight,
      clientHeight: log.clientHeight,
    });
  }

  async function scrollToBottom({ smooth = false }: { smooth?: boolean } = {}) {
    const current = scrollRequest.begin();
    await tick();
    if (!current() || !log) return;
    log.scrollTo({ top: log.scrollHeight, behavior: smooth ? "smooth" : "auto" });
    userPinnedToBottom = true;
    hasUnreadBelow = false;
  }

  function handleLogScroll() {
    if (!log) return;
    userPinnedToBottom = isNearBottom(log);
    if (userPinnedToBottom) {
      hasUnreadBelow = false;
    }
  }

  function handleComposerKeydown(event: KeyboardEvent) {
    if (event.key !== "Enter" || event.shiftKey || event.isComposing) return;
    event.preventDefault();
    void sendCurrentMessage();
  }

  const COMPOSER_MAX_HEIGHT_REM = 11; // must match `textarea { max-height: 11rem }` below

  function resizeComposer() {
    if (!composer) return;
    const rootFontSizePx = parseFloat(getComputedStyle(document.documentElement).fontSize);
    const maxHeightPx = COMPOSER_MAX_HEIGHT_REM * rootFontSizePx;
    composer.style.height = "0px";
    const nextHeight = Math.min(composer.scrollHeight, maxHeightPx);
    composer.style.height = `${nextHeight}px`;
    composer.style.overflowY = composer.scrollHeight > maxHeightPx ? "auto" : "hidden";
  }

  function insertTranscript(text: string) {
    if (!composer) return;
    const cursor = composer.selectionStart;
    const before = activeDraft.text.slice(0, cursor);
    const after = activeDraft.text.slice(cursor);
    // Providers return trimmed text; keep it from joining its neighbours.
    if (/\S$/.test(before) && /^\S/.test(text)) text = ` ${text}`;
    if (/^[\p{L}\p{N}]/u.test(after) && /\S$/.test(text)) text += " ";
    updateDraftText(before + text + after);
    const target = composer;
    void tick().then(() => {
      if (target !== composer) return;
      target.focus();
      target.setSelectionRange(cursor + text.length, cursor + text.length);
    });
  }

  function updateDraftText(text: string) {
    const threadId = composerThreadId;
    if (threadId) setChatDraftText(threadId, text);
    else earlyText = text;
  }

  /** A starter idea fills an empty box and never replaces what was typed. */
  function useStarter(text: string) {
    if (activeDraft.text.trim() === "") updateDraftText(text);
    composer?.focus();
    void tick().then(resizeComposer);
  }

  async function removeContribution(contribution: import("$lib/api").ChatContribution) {
    const threadId = $activeChatThread?.id;
    if (!threadId) return;
    try {
      await removeChatContributionFromThread(
        threadId,
        contribution.source_app_id,
        contribution.kind,
        contribution.item_id,
      );
      sendError = null;
    } catch (error) {
      sendError = `Couldn't remove the attached context. ${String(error)}`;
    }
  }

  function contributionStatus(contribution: import("$lib/api").ChatContribution): string {
    return `${contribution.lifecycle} · ${contribution.completeness}`;
  }

  function canUseContribution(contribution: import("$lib/api").ChatContribution): boolean {
    return contribution.kind === "text-snapshot" && contribution.lifecycle === "accepted" && contribution.completeness === "complete";
  }

  function useContributionText(contribution: import("$lib/api").ChatContribution) {
    if (!canUseContribution(contribution)) return;
    const text = typeof contribution.body === "object" && contribution.body && "text" in contribution.body
      ? String((contribution.body as Record<string, unknown>).text ?? "")
      : contribution.title;
    updateDraftText([activeDraft.text.trim(), text].filter(Boolean).join("\n\n"));
  }

  async function handleProfileChange(event: Event) {
    const target = event.currentTarget as HTMLSelectElement;
    const [appId, profileName] = target.value.split("/");
    const threadId = $activeChatThread?.id;
    if (!threadId || !appId || !profileName) return;
    try {
      await selectAssistantProfile(threadId, appId, profileName);
      sendError = null;
    } catch (error) {
      sendError = describeChatActionError("profile", error);
    }
  }

  async function handleAgentEngineChange(event: Event) {
    const select = event.currentTarget as HTMLSelectElement;
    const value = select.value;
    if (!$activeChatThread) return;
    try {
      await selectChatAgentEngine($activeChatThread.id, value === "plain-llm" ? null : value);
      sendError = null;
    } catch (error) {
      sendError = describeChatActionError("engine", error);
    }
  }

  async function handleModelProfileChange(event: Event) {
    const value = (event.currentTarget as HTMLSelectElement).value;
    if (!$activeChatThread) return;
    try {
      await selectModelProfile($activeChatThread.id, value === "chat-default" ? null : value);
      sendError = null;
      await loadAvailableTools();
    } catch (error) {
      sendError = describeChatActionError("model-profile", error);
    }
  }

  async function acceptUpdatedModelProfile() {
    if (!$activeChatThread || !selectedModelProfile) return;
    try {
      await selectModelProfile(
        $activeChatThread.id,
        `${selectedModelProfile.source_app_id}/${selectedModelProfile.profile_id}`,
      );
      sendError = null;
    } catch (error) {
      sendError = describeChatActionError("model-profile", error);
    }
  }

  async function handleNewChat() {
    threadActionError = null;
    opening += 1;
    try {
      await createNewChatThread();
    } catch (error) {
      threadActionError = describeChatActionError("create", error);
    } finally {
      opening -= 1;
    }
  }

  async function handleSelectThread(threadId: string) {
    threadActionError = null;
    opening += 1;
    try {
      await selectChatThread(threadId);
      threadListOpen = false;
    } catch (error) {
      threadActionError = describeChatActionError("open", error);
    } finally {
      opening -= 1;
    }
  }

  function beginRename(threadId: string, title: string) {
    deleteConfirmThreadId = null;
    renamingThreadId = threadId;
    renameDraft = title;
  }

  async function commitRename(threadId: string) {
    const title = renameDraft.trim();
    if (title === "") return;
    try {
      await renameExistingChatThread(threadId, title);
      // Success closes the editor; failure keeps it open so the typed
      // title survives for a retry.
      renamingThreadId = null;
      threadActionError = null;
    } catch (error) {
      threadActionError = describeChatActionError("rename", error);
    }
  }

  function cancelRename() {
    const threadId = renamingThreadId;
    renamingThreadId = null;
    void restoreFocus(threadId, ".thread-button");
  }

  /** Returns the keyboard to where a small editor or question was opened. */
  async function restoreFocus(threadId: string | null, control: string) {
    await tick();
    [...document.querySelectorAll<HTMLElement>("[data-thread]")]
      .find((row) => row.dataset.thread === threadId)
      ?.querySelector<HTMLElement>(control)
      ?.focus();
  }

  function focusOnMount(node: HTMLElement) {
    node.focus();
  }

  function handleRenameKeydown(event: KeyboardEvent, threadId: string) {
    if (event.key === "Enter") {
      event.preventDefault();
      void commitRename(threadId);
      return;
    }
    if (event.key === "Escape") {
      event.preventDefault();
      cancelRename();
    }
  }

  function requestDelete(threadId: string) {
    renamingThreadId = null;
    deleteConfirmThreadId = threadId;
    void followOpenReply(threadId);
  }

  function cancelDelete() {
    const threadId = deleteConfirmThreadId;
    deleteConfirmThreadId = null;
    void restoreFocus(threadId, ".delete-chat");
  }

  let deletingThreadId = $state<string | null>(null);

  async function handleDelete(threadId: string) {
    deletingThreadId = threadId;
    try {
      if ($sendingChatThreadIds.has(threadId)) await cancelAndDeleteChatThread(threadId);
      else await deleteExistingChatThread(threadId);
      // Success closes the confirmation; failure keeps it open for a retry.
      deleteConfirmThreadId = null;
      threadActionError = null;
    } catch (error) {
      threadActionError = describeChatActionError("delete", error);
      void followOpenReply(threadId);
      return;
    } finally {
      deletingThreadId = null;
    }
    if (!$activeChatThread) {
      await handleNewChat();
    }
    await tick();
    document.querySelector<HTMLElement>(".new-chat")?.focus();
  }

  async function cancelActiveMessage() {
    try {
      await cancelMessageForActiveThread();
      sendError = null;
    } catch (error) {
      sendError = describeChatActionError("cancel", error);
    }
  }

  const importDate = new Intl.DateTimeFormat(undefined, { dateStyle: "medium" });

  let threadQuery = $state("");
  let allTitlesShown = $state(false);
  const TITLES_SHOWN = 5;
  const searching = $derived(threadQuery.trim() !== "");
  const titleMatches = $derived(
    $chatThreads
      .filter((thread) => foldText(thread.title).includes(foldText(threadQuery.trim())))
      .toSorted((a, b) => Date.parse(b.updated_at) - Date.parse(a.updated_at)),
  );
  // Found messages are listed below the titles and must stay in reach.
  const listedThreads = $derived(searching && !allTitlesShown ? titleMatches.slice(0, TITLES_SHOWN) : titleMatches);

  $effect(() => {
    if (searching) return;
    allTitlesShown = false;
    clearSearchMarks();
  });
  onDestroy(clearSearchMarks);

  async function openMatch(match: ChatSearchMatch) {
    if ($activeChatThread?.id !== match.thread_id) {
      await handleSelectThread(match.thread_id);
      if ($activeChatThread?.id !== match.thread_id) return;
    }
    threadListOpen = false;
    await tick();
    // Opening a chat goes to its end; the found message comes instead.
    scrollRequest.invalidate();
    const message = log?.querySelector<HTMLElement>(`[data-message="${CSS.escape(match.position.message_id)}"]`);
    if (!log || !message) return;
    const words = match.snippet.filter((part) => part.matched).map((part) => part.text);
    const place = markWords(message, words)?.getBoundingClientRect() ?? message.getBoundingClientRect();
    log.scrollTop += place.top - log.getBoundingClientRect().top - log.clientHeight / 4;
    message.focus({ preventScroll: true });
  }

  function dateGroup(iso: string): string {
    const today = new Date();
    const startOfDay = (daysAgo: number) =>
      new Date(today.getFullYear(), today.getMonth(), today.getDate() - daysAgo).getTime();
    const time = Date.parse(iso);
    if (time >= startOfDay(0)) return "Today";
    if (time >= startOfDay(1)) return "Yesterday";
    return time >= startOfDay(7) ? "Previous 7 days" : "Older";
  }

  function threadMeta(thread: ChatThreadSummary): string {
    const countLabel = thread.message_count === 1 ? "1 message" : `${thread.message_count} messages`;
    return `${relativeTime(thread.updated_at)} · ${countLabel}`;
  }

  function assistantMessageNumber(messages: ChatMessageView[], index: number): number {
    return messages.slice(0, index + 1).filter((message) => message.role === "assistant").length;
  }

  function receiptFor(message: ChatMessageView) {
    const clientRequestId = message.client_request_id;
    if (!clientRequestId || !$activeChatThread?.prompt_receipts) return null;
    return $activeChatThread.prompt_receipts[clientRequestId] ?? null;
  }

  function promptReceiptLabel(messages: ChatMessageView[], index: number): string | null {
    const receipt = receiptFor(messages[index]);
    if (!receipt) return null;

    for (let previousIndex = index - 1; previousIndex >= 0; previousIndex -= 1) {
      const previousReceipt = receiptFor(messages[previousIndex]);
      if (!previousReceipt) continue;
      return previousReceipt.system_prompt_digest === receipt.system_prompt_digest
        ? null
        : "System prompt changed";
    }

    return "System prompt used";
  }

  function relativeTime(iso: string): string {
    const then = new Date(iso).getTime();
    const diff = Date.now() - then;
    const mins = Math.floor(diff / 60000);
    if (mins < 1) return "just now";
    if (mins < 60) return `${mins}m ago`;
    const hours = Math.floor(mins / 60);
    if (hours < 24) return `${hours}h ago`;
    const days = Math.floor(hours / 24);
    if (days < 7) return `${days}d ago`;
    return new Date(iso).toLocaleDateString();
  }
</script>

<svelte:window onkeydown={closePanelOnEscape} />

<section class="chat" role="presentation" ondragover={dragFiles} ondragleave={dragFiles} ondrop={dragFiles}>
  <aside class="threads">
    <div class="threads-header">
      <button type="button" class="new-chat" onclick={() => void handleNewChat()}>
        <svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true">
          <path d="M12 5v14M5 12h14" stroke="currentColor" stroke-width="2" stroke-linecap="round" fill="none" />
        </svg>
        New chat
      </button>
    </div>
    <button
      type="button"
      class="mobile-list-toggle"
      aria-expanded={threadListOpen}
      aria-controls="chat-thread-list"
      onclick={() => (threadListOpen = !threadListOpen)}
    >
      All chats
    </button>
    {#if threadActionError}
      <div class="thread-error" role="alert">
        <span>{threadActionError}</span>
        <button type="button" class="mini-btn ghost" onclick={() => (threadActionError = null)}>Dismiss</button>
      </div>
    {/if}
    <div id="chat-thread-list" class="thread-list" class:mobile-open={threadListOpen} class:searching>
      {#if $chatThreads.length > 1 || threadQuery !== ""}
        <input class="thread-search" type="search" maxlength="200" bind:value={threadQuery} placeholder="Search chats" aria-label="Search chats" />
        {#if searching}
          <h3 class="thread-group">Titles</h3>
          {#if titleMatches.length === 0}<p class="no-match">No chat title matches.</p>{/if}
        {/if}
      {/if}
      {#each listedThreads as thread, threadIndex (thread.id)}
        {@const group = dateGroup(thread.updated_at)}
        {#if !searching && (threadIndex === 0 || dateGroup(listedThreads[threadIndex - 1].updated_at) !== group)}
          <h3 class="thread-group">{group}</h3>
        {/if}
        <div class="thread-item" data-thread={thread.id} class:active={$activeChatThread?.id === thread.id}>
          {#if renamingThreadId === thread.id}
            <div class="thread-rename">
              <input
                bind:this={renameInput}
                bind:value={renameDraft}
                onkeydown={(event) => handleRenameKeydown(event, thread.id)}
                aria-label="rename chat"
              />
              {#if renameDraft.trim() === ""}<span class="rename-hint">A chat needs a name.</span>{/if}
              <div class="thread-rename-actions">
                <button type="button" class="mini-btn" disabled={renameDraft.trim() === ""} onclick={() => void commitRename(thread.id)}>Save</button>
                <button type="button" class="mini-btn ghost" onclick={cancelRename}>Cancel</button>
              </div>
            </div>
          {:else}
            <button type="button" class="thread-button" onclick={() => void handleSelectThread(thread.id)}>
              <span class="thread-title">
                {thread.title}
                {#if $sendingChatThreadIds.has(thread.id) && thread.id !== $activeChatThread?.id}
                  <span class="thread-working" aria-hidden="true" title="Working on a reply"></span>
                  <span class="sr-only">Working on a reply</span>
                {/if}
              </span>
              <span class="thread-time">{threadMeta(thread)}</span>
            </button>
            {#if deleteConfirmThreadId === thread.id}
              <!-- svelte-ignore a11y_no_static_element_interactions -->
              <div class="thread-confirm-delete" onkeydown={(event) => {
                if (event.key !== "Escape") return;
                event.preventDefault();
                cancelDelete();
              }}>
                {#if $sendingChatThreadIds.has(thread.id)}
                  <span>This chat is still replying. Deleting it stops the reply first.</span>
                {:else}
                  <span>Delete this chat permanently? This cannot be undone.</span>
                {/if}
                <div class="thread-confirm-actions">
                  <button
                    type="button"
                    class="mini-btn danger"
                    disabled={deletingThreadId === thread.id}
                    onclick={() => void handleDelete(thread.id)}
                  >
                    {$sendingChatThreadIds.has(thread.id) ? "Cancel and delete" : "Delete"}
                  </button>
                  <button type="button" class="mini-btn ghost" use:focusOnMount onclick={cancelDelete}>Cancel</button>
                </div>
              </div>
            {:else}
              <div class="thread-actions">
                <button
                  type="button"
                  class="icon-btn"
                  aria-label="rename chat"
                  onclick={() => beginRename(thread.id, thread.title)}
                >
                  <svg viewBox="0 0 24 24" width="14" height="14" aria-hidden="true">
                    <path
                      d="M4 20h4L18.5 9.5a2.12 2.12 0 0 0-3-3L5 17v3z"
                      stroke="currentColor"
                      stroke-width="1.6"
                      fill="none"
                      stroke-linejoin="round"
                    />
                  </svg>
                </button>
                <button
                  type="button"
                  class="icon-btn danger delete-chat"
                  aria-label="delete chat"
                  onclick={() => requestDelete(thread.id)}
                >
                  <svg viewBox="0 0 24 24" width="14" height="14" aria-hidden="true">
                    <path
                      d="M5 7h14M10 7V5h4v2M6 7l1 13h10l1-13"
                      stroke="currentColor"
                      stroke-width="1.6"
                      fill="none"
                      stroke-linecap="round"
                      stroke-linejoin="round"
                    />
                  </svg>
                </button>
              </div>
            {/if}
          {/if}
        </div>
      {/each}
      {#if listedThreads.length < titleMatches.length}
        <button type="button" class="mini-btn ghost all-titles" onclick={() => (allTitlesShown = true)}>
          Show all {titleMatches.length} titles
        </button>
      {/if}
      {#if searching}<ChatSearchResults query={threadQuery.trim()} onOpen={(match) => void openMatch(match)} />{/if}
    </div>
  </aside>

  <div class="conversation">
    <header class="conversation-header">
      <div class="conversation-title">
        <h2>{$activeChatThread?.title ?? "New chat"}</h2>
        {#if shownIdentity}
          <div class="active-identity" role="group" aria-label="Active identity">
            <span class="identity-name">{shownIdentity.display_name ?? "Deleted identity"}</span>
            <ModelAccessBadge access={shownIdentity.model_access} />
          </div>
        {/if}
      </div>
      <div class="header-right">
        {#if !identityDeleted}
          <button
            type="button"
            class="tools-toggle"
            aria-expanded={toolsOpen}
            aria-controls="chat-tools-inspector"
            onclick={toggleTools}
          >
            Tools
            <svg viewBox="0 0 24 24" width="13" height="13" aria-hidden="true" class:open={toolsOpen}>
              <path d="M6 9l6 6 6-6" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round" />
            </svg>
          </button>
          <button
            type="button"
            class="tools-toggle"
            aria-expanded={modelContextOpen}
            aria-controls="chat-model-context-inspector"
            onclick={toggleModelContext}
          >
            Model context
            <svg viewBox="0 0 24 24" width="13" height="13" aria-hidden="true" class:open={modelContextOpen}>
              <path d="M6 9l6 6 6-6" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round" />
            </svg>
          </button>
        {/if}
      </div>
    </header>

    {#if $activeChatThread && $activeChatThread.messages.length === 0 && ($identities.length > 0 || $activeChatThread.identity_id)}
      <div class="identity-binding" role="group" aria-label="Identity for this chat">
        <label for="active-identity">Identity</label>
        <select
          id="active-identity"
          value={$activeChatThread.identity_id ?? ""}
          onchange={(event) => {
            void bindIdentity(event.currentTarget.value);
          }}
        >
          <option value="">Chat (no named identity)</option>
          {#each $identities as identity (identity.id)}
            <option value={identity.id}>{identity.display_name} · {modelAccessCopy[identity.model_access].label}</option>
          {/each}
          {#if identityDeleted}
            <option value={$activeChatThread.identity_id} disabled>Deleted identity</option>
          {/if}
        </select>
        <span class="binding-note">
          {#if shownIdentity}{modelAccessCopy[shownIdentity.model_access].detail}{/if}
          You can change the identity only before the first message.
        </span>
      </div>
    {/if}
    {#if identityDeleted}
      <p class="identity-error" role="status">
        {$activeChatThread?.messages.length
          ? "This chat's identity was deleted. You can still read the chat. Start a new chat to continue."
          : "This chat's identity was deleted. Choose another one to continue."}
      </p>
    {/if}
    {#if identityError && !$hostUnreachable}<p class="identity-error" role="alert">{identityError}</p>{/if}

    {#if activeThreadWorking || waitingForApproval}
      <div class="activity-banner" class:waiting={waitingForApproval} role="status" aria-live="polite">
        <strong>{replyPhase}</strong>
        <span>
          {#if waitingForApproval}
            Respond to the approval prompt to continue.
          {/if}
          <span class="elapsed" aria-hidden="true">{elapsed}</span>
        </span>
        <button type="button" class="cancel-run" onclick={() => void cancelActiveMessage()}>Cancel</button>
      </div>
    {/if}

    {#if $activeChatThread}
      {#key `${$activeChatThread.resource_id}:${$activeChatThread.revision}`}
        <!-- Extension contexts are init-only. Remount on thread or revision
             changes so inline apps never retain stale conversation context. -->
        <section class="chat-extensions" aria-label="Conversation app actions">
          <ChatExtensionSlot pointName="composer-actions" context={{ thread_id: $activeChatThread.id, draft_id: $activeChatThread.id, action: "review" }} />
        </section>
      {/key}
    {/if}

    {#if toolsOpen && !identityDeleted}
      <section id="chat-tools-inspector" class="tools-inspector">
        {#if toolsError}
          <p class="tools-empty" role="alert">
            {toolsError}
            <button type="button" class="mini-btn" onclick={() => void loadAvailableTools()}>
              Retry
            </button>
          </p>
        {:else if toolGroups.length === 0}
          <p class="tools-empty">No tools available right now.</p>
        {:else}
          {#each toolGroups as group (group.id)}
            <div class="tool-group">
              <h3 class="tool-group-label">{group.name}</h3>
              <ul class="tool-rows">
                {#each group.tools as tool (tool.capability)}
                  <li class="tool-row">
                    <strong>{tool.title}</strong>
                    <span
                      class="tool-state"
                      class:approval={tool.grantCondition === "requires-approval"}
                      class:notify={tool.grantCondition === "notify"}
                    >{CONDITION_NAMES[tool.grantCondition]}</span>
                    <p>{firstSentence(tool.description)}</p>
                    <details>
                      <summary>Details</summary>
                      <code>{group.id}/{tool.capability}</code>
                      <p>{tool.description}</p>
                    </details>
                  </li>
                {/each}
              </ul>
            </div>
          {/each}
        {/if}
      </section>
    {/if}

    {#if modelContextOpen && !identityDeleted}
      <section
        id="chat-model-context-inspector"
        class="tools-inspector"
        aria-labelledby="chat-model-context-title"
        tabindex="-1"
      >
        <h3 id="chat-model-context-title">Model context</h3>
        {#if context && $activeChatThread}
          <ConversationContext thread={$activeChatThread} {context} />
        {/if}
        <p class="tools-empty">Stored app context is revalidated against its original Run and grant before every send. Tools remain independently grant-controlled.</p>
        <p class="tools-empty">The selected provider or delegated agent may apply behavior outside the payload Kestral sends.</p>
        {#if promptPreviewStatus === "loading"}<p role="status">Refreshing prompt context…</p>{/if}
        {#if promptPreviewStatus === "error"}<p class="send-error" role="alert">{promptPreviewError}</p>{/if}
          {#if promptPreview}
          <section class="tool-group">
            <h4 class="tool-group-label">Current mode</h4>
            <p>{promptPreview.runtime.mode} · {promptPreview.runtime.connector_kind} · {promptPreview.runtime.model_id}</p>
            <p>{promptPreview.runtime.host_version}</p>
          </section>
          <section class="tool-group">
            <h4 class="tool-group-label">Current authoritative prompt layers</h4>
            {#each promptPreview.layers as layer}
              <div class="inline-layer">
                <strong>{layer.title}</strong>
                <small>{layer.kind}</small>
                <small>{layer.included ? "included" : "excluded"}</small>
                <span>{layer.source ?? "No source"}</span>
                <pre>{layer.content}</pre>
              </div>
            {/each}
          </section>
          <section class="tool-group">
            <h4 class="tool-group-label">Stored app context</h4>
            {#each $activeChatThread?.injected_contexts ?? [] as context}
              <div class="inline-layer">
                <strong>{context.source_app_id} · {context.source_app_version}</strong>
                <small>{context.item_id} · revision {context.revision}</small>
                <small>Source Run {context.source_run_id}</small>
                {#if contextIsStale(context)}<small>Not sent any more: the app was updated or removed.</small>{/if}
                <pre>{context.content}</pre>
              </div>
            {:else}
              <p class="tools-empty">No app has stored model context for this thread.</p>
            {/each}
          </section>
          <section class="tool-group">
            <h4 class="tool-group-label">Tools</h4>
            {#each toolGroups as group}
              <div class="inline-layer">
                <strong>{group.name}</strong>
                {#each group.tools as tool}
                  <span>{tool.title}: {firstSentence(tool.description)} ({CONDITION_NAMES[tool.grantCondition]})</span>
                {/each}
              </div>
            {:else}
              <p class="tools-empty">No tools are currently available.</p>
            {/each}
          </section>
        {/if}
      </section>
    {/if}

    <div class="log-shell">
      <div class="log" bind:this={log} onscroll={handleLogScroll}>
        {#if isEmpty}
          <section class="empty-state">
            <div class="greeting">
              <div class="greeting-avatar" aria-hidden="true">
                <KestralMark size="1.375rem" />
              </div>
              <h1>Ask anything</h1>
              <p>…or start with one of these ideas.</p>
            </div>
            <div class="suggestions">
              <button type="button" class="suggestion" onclick={() => useStarter("Draft a friendly message to reschedule lunch.")}>
                <span class="suggestion-title">Draft a message</span>
                <span class="suggestion-sub">Find the right words</span>
              </button>
              <button type="button" class="suggestion" onclick={() => useStarter("Explain why the sky changes color at sunset.")}>
                <span class="suggestion-title">Explain a topic</span>
                <span class="suggestion-sub">Make something clearer</span>
              </button>
              <button type="button" class="suggestion" onclick={() => useStarter("Brainstorm five simple weekend project ideas.")}>
                <span class="suggestion-title">Brainstorm ideas</span>
                <span class="suggestion-sub">Explore a few directions</span>
              </button>
            </div>
          </section>
        {:else}
          <div class="sr-only" role="status">{replyAnnouncement}</div>
          <div class="messages">
            {#if $activeChatThread?.imported}
              {@const origin = $activeChatThread.imported}
              {@const leftBehind = omissionText(origin.omitted)}
              <p class="import-note">
                Imported from {SOURCE_NAMES[origin.source]} on {importDate.format(new Date(origin.imported_at))}.{leftBehind ? ` Not taken over: ${leftBehind}.` : ""}
              </p>
            {/if}
            {#each ($activeChatThread?.messages ?? []) as message, messageIndex (message.id)}
              {#if (showMetadata || message.role !== "tool-status") && !isIncompleteReplyNote($activeChatThread?.messages ?? [], messageIndex)}
                {@const note = incompleteReplyNote($activeChatThread?.messages ?? [], messageIndex)}
                {@const unfinished = !activeThreadWorking && chatInstalled
                  && isUnfinishedReply($activeChatThread?.messages ?? [], messageIndex, note !== null)}
                {#if context?.history?.first_message_id === message.id && $activeChatThread && !activeThreadWorking}
                  <LongChatNote thread={$activeChatThread} {context} showContext={showModelContext} />
                {/if}
                <div class="message-stack" data-message={message.id} tabindex="-1">
                  <ChatMessage
                    message={message}
                    authorName={replyAuthor($activeChatThread?.messages ?? [], messageIndex)}
                    threadId={$activeChatThread?.id ?? ""}
                    threadResourceId={$activeChatThread?.resource_id ?? ""}
                    assistantMessageNumber={assistantMessageNumber($activeChatThread?.messages ?? [], messageIndex)}
                    {showMetadata}
                    {showThinking}
                    {readingObservation}
                    incompleteNote={note}
                    onAttach={chatInstalled ? (file) => attachFiles([file]) : undefined}
                    onSendAgain={!activeThreadWorking && chatInstalled && messageIndex === lastUserMessageIndex
                      ? () => void resend(message)
                      : undefined}
                    permissionHolder={threadPrincipal()}
                    onRetryPlain={!activeThreadWorking
                      && !$activeChatThread?.identity_id
                      && messageIndex + (note === null ? 0 : 1) === ($activeChatThread?.messages.length ?? 0) - 1
                      && lastUserMessageIndex >= 0
                      ? retryWithPlainLlm
                      : undefined}
                    onRetry={unfinished ? retryLastMessage : undefined}
                    onEdit={unfinished
                      || (!activeThreadWorking && message.status === "interrupted" && messageIndex === lastUserMessageIndex)
                      ? editLastMessage
                      : undefined}
                    onContinue={!activeThreadWorking && chatInstalled && isCutOffNote(message)
                      && messageIndex === ($activeChatThread?.messages.length ?? 0) - 1
                      ? () => void sendAgain("Continue from where you stopped.")
                      : undefined}
                    pinned={pinnedMessages.has(message.id)}
                    onPin={(context?.history || pinnedMessages.has(message.id)) && message.role !== "tool-status" && message.status === "completed" && message.text.trim()
                      ? () => void togglePin(message.id)
                      : undefined}
                    beingRead={$reading?.messageId === message.id}
                    onReadAloud={$reading?.messageId === message.id
                      ? stopReading
                      : voiceProvider && message.role === "assistant" && message.status === "completed" && message.text.trim()
                        ? () => readAloud(voiceProvider!.provider_app_id, $activeChatThread?.id ?? "", message)
                        : undefined}
                  />
                  {#if message.role === "user"}
                    {@const receipt = receiptFor(message)}
                    {@const receiptLabel = promptReceiptLabel($activeChatThread?.messages ?? [], messageIndex)}
                    {#if receipt?.recalls?.length}
                      <RecallNote recalls={receipt.recalls} permissionHolder={threadPrincipal()} />
                    {/if}
                    {#if receipt && (receiptLabel || hasStoredContext(receipt))}
                      <details class="prompt-receipt">
                        <summary>
                          {receiptLabel ?? "App context used"}
                          {#if receipt.injected_context}
                            · {receipt.injected_context.exact_message === null ? "app metadata only" : "exact app text recorded"}
                          {/if}
                        </summary>
                        <p class="receipt-meta"><time datetime={receipt.created_at}>{localTime(receipt.created_at)}</time></p>
                        {#if receipt.history}
                          <p class="receipt-meta">
                            Earlier messages: {receipt.history.sent} word for word, {receipt.history.pinned.length} pinned,
                            {receipt.history.summarized} in the summary, {receipt.history.left_out} not sent.
                          </p>
                        {/if}
                        <details class="receipt-hash">
                          <summary>Details</summary>
                          <code>{receipt.system_prompt_digest}</code>
                        </details>
                        {#if receiptLabel}
                          <pre>{receipt.system_prompt}</pre>
                          {#each receipt.layers as layer}
                            <section class="receipt-layer">
                              <strong>{layer.title}</strong>
                              <span>{layer.kind}</span>
                              <span>{layer.source ?? "No source"}</span>
                            </section>
                          {/each}
                        {/if}
                        {#if receipt.injected_context}
                          <section class="receipt-layer injected-context-receipt">
                            <strong>Grant-authorized app context</strong>
                            <span>Message digest {receipt.injected_context.message_digest}</span>
                            {#each receipt.injected_context.entries as entry}
                              <div class="injected-context-source">
                                <span>{entry.source_app_name} {entry.source_app_version} · {entry.source_app_id}</span>
                                <span>{entry.item_id} · revision {entry.revision}</span>
                                <span>Run {entry.source_run_id} · grant {entry.grant_id}</span>
                                <span>Content digest {entry.content_digest}</span>
                              </div>
                            {/each}
                            {#if receipt.injected_context.exact_message !== null}
                              <pre>{receipt.injected_context.exact_message}</pre>
                            {:else}
                              <p class="tools-empty">Exact text was not recorded for this request.</p>
                            {/if}
                          </section>
                        {/if}
                      </details>
                    {/if}
                  {/if}
                </div>
              {/if}
            {/each}
            {#if activeThreadWorking && (streamingReply?.text || (showThinking && streamingReply?.reasoning))}
              <ChatMessage
                message={{
                  id: "active-assistant-work",
                  role: "assistant",
                  text: streamingReply?.text ?? "",
                  reasoning: streamingReply?.reasoning || null,
                  run_id: null,
                  artifact_ids: [],
                  status: "pending",
                  // The in-flight reply is not a persisted message yet, so it
                  // carries no host timestamp. Extensions are gated on one, and
                  // inventing a time here would be the only thing that let this
                  // placeholder look like a completed response.
                  created_at: "",
                  completed_at: null,
                }}
                threadId={$activeChatThread?.id ?? ""}
                threadResourceId={$activeChatThread?.resource_id ?? ""}
                {showMetadata}
                {showThinking}
              />
            {/if}
          </div>
        {/if}
      </div>

      {#if hasUnreadBelow}
        <button
          type="button"
          class="jump-to-bottom"
          aria-label="Jump to bottom"
          onclick={() => void scrollToBottom({ smooth: true })}
        >
          New messages
        </button>
      {/if}
    </div>

    <!-- Safari does not focus a button that is tapped. The form takes the focus
         instead, so the layout for typing stays until the click arrives. -->
    <form class="composer" class:dragging={draggingFiles} tabindex="-1" onsubmit={send}>
      {#if $hostConfig && !modelProviderConfigured}
        <div class="provider-setup" role="status">
          <span>No model provider is configured. Chat will return setup guidance until you choose one.</span>
          <button
            type="button"
            onclick={() => openAppSettings("llm-provider", "LLM Provider")}
          >
            Configure model provider
          </button>
        </div>
      {/if}
      {#if $activeChatThread && $chatSendNotices.has($activeChatThread.id)}
        <p class="send-error" role="status">{$chatSendNotices.get($activeChatThread.id)}</p>
      {/if}
      {#if sendError}
        <p class="send-error" role="alert">
          {sendError}
          {#if sendErrorIdentity !== null && sendErrorIdentity === $activeChatThread?.identity_id}
            {@const identity = sendErrorIdentity}
            <button type="button" class="mini-btn" onclick={() => openAppPermissions(identity)}>Open Permissions</button>
          {/if}
        </p>
      {/if}
      {#if activeDraft.contributions.length > 0}
        <div class="draft-contexts" aria-label="Attached contributions">
          {#each activeDraft.contributions as contribution (`${contribution.source_app_id}/${contribution.kind}/${contribution.item_id}`)}
            <details class="draft-context-chip">
              <summary>
                <strong>{contribution.title}</strong>
                <span>{contribution.kind}</span>
                <span>{contribution.source_app_id}/{contribution.item_id}</span>
                <span>{contributionStatus(contribution)}</span>
              </summary>
              <pre>{JSON.stringify(contribution.body, null, 2)}</pre>
              <div class="thread-actions-inline">
                <button type="button" class="mini-btn ghost" onclick={() => void removeContribution(contribution)}>Remove</button>
                {#if canUseContribution(contribution)}
                  <button type="button" class="mini-btn ghost" onclick={() => useContributionText(contribution)}>Use selected snapshot</button>
                {/if}
              </div>
            </details>
          {/each}
        </div>
      {/if}
      {#if talking && voiceProvider}
        <VoiceConversation {...talking} speaker={voiceProvider} send={sendSpoken} onClose={() => (talking = null)} />
      {/if}
      {#if $reading}<ReadAloudBar reading={$reading} />{/if}
      {#if composerThreadId && $activeChatThread}
        <ComposerImages
          thread={$activeChatThread}
          modelKey={JSON.stringify([$activeChatThread.identity_id, $activeChatThread.model_profile_receipt, $hostConfig?.host.default_llm_profile, $hostConfig?.connectors])}
          bind:blocked={imagesBlocked}
        />
        {#if tooLong}<p class="composer-warning" role="status">{tooLong}</p>{/if}
        {#if budgetNote}
          <p class="composer-warning" role="status">
            {budgetNote}
            <button type="button" class="mini-btn" onclick={openUsage}>Open Usage</button>
          </p>
        {/if}
        {#if pinError}<p class="send-error" role="alert">{pinError}</p>{/if}
        <ComposerDocuments thread={$activeChatThread} permissionHolder={threadPrincipal()} />
      {/if}
      {#if chatChoicesError && !$hostUnreachable}
        <p class="send-error" role="alert">
          {chatChoicesError}
          <button type="button" class="mini-btn" onclick={() => void loadChatChoices()}>Retry</button>
        </p>
      {/if}
      <button
        type="button"
        class="mini-btn options-toggle"
        aria-expanded={optionsOpen}
        aria-controls="composer-options composer-tools"
        onclick={() => (optionsOpen = !optionsOpen)}
      >
        Options
      </button>
      <div id="composer-options" class="composer-options" class:open={optionsOpen}>
        {#if usableProfiles.length > 1}
          <label class="profile-select">
            <span>Assistant profile</span>
            <select value={selectedAssistantProfile} onchange={handleProfileChange} aria-describedby="profile-help">
              {#each usableProfiles as profile}
                <option value={`${profile.app_id}/${profile.profile_name}`}>
                  {profile.app_display_name} / {profile.title}
                </option>
              {/each}
            </select>
          </label>
          <div id="profile-help" class="profile-help">
            {#each usableProfiles as profile}
              <p>
                <strong>{profile.app_display_name} / {profile.title}</strong>
                <span>{profile.description}</span>
              </p>
            {/each}
            {#each availableProfiles.filter((profile) => profile.availability !== "available") as profile}
              <p class="profile-unavailable">
                <strong>{profile.app_display_name} / {profile.title}</strong>
                <span>{profile.availability_reason ?? "Unavailable"}</span>
                <span>{profile.suggested_capability_refs.length} suggested capabilities; {profile.suggested_agent_engine_contract ?? "no engine"}</span>
              </p>
            {/each}
          </div>
        {/if}
        {#if $activeChatThread?.identity_id}
          {#if activeIdentity}
            <p class="pinned-setup">
              {activeIdentity.display_name} always uses {appName(activeIdentity.agent_app_id)} with {activeIdentity.profile_id}.
            </p>
          {/if}
        {:else if availableModelProfiles.length > 0 || $activeChatThread?.model_profile_receipt}
          <section class="model-profile-choice" aria-labelledby="model-profile-label">
            <label class="profile-select">
              <span id="model-profile-label">Model profile</span>
              <select
                value={$activeChatThread?.model_profile_receipt
                  ? `${$activeChatThread.model_profile_receipt.source_app_id}/${$activeChatThread.model_profile_receipt.profile_id}`
                  : "chat-default"}
                onchange={handleModelProfileChange}
                aria-describedby="model-profile-help"
              >
                <option value="chat-default">Chat default</option>
                {#each usableModelProfiles as profile}
                  <option value={`${profile.source_app_id}/${profile.profile_id}`}>
                    {profile.source_app_name} · {profile.title} · {profile.model}
                  </option>
                {/each}
              </select>
            </label>
            <div id="model-profile-help" class="model-profile-help">
              {#if $activeChatThread?.model_profile_receipt && !selectedModelProfileIsCurrent}
                <p role="status">
                  This profile changed or is unavailable. Chat will use its default until you review it.
                  {#if selectedModelProfile?.available}
                    <button type="button" class="mini-btn" onclick={() => void acceptUpdatedModelProfile()}>
                      Use updated profile
                    </button>
                  {/if}
                </p>
              {:else if selectedModelProfile}
                <p>
                  <strong>{selectedModelProfile.model}</strong>
                  via {selectedModelProfile.connector_id}. {selectedModelProfile.effective_tool_refs.length}
                  of {selectedModelProfile.tool_refs.length} profile tools available.
                </p>
                {#if selectedModelProfile.unavailable_tool_refs.length > 0}
                  <p class="profile-warning" role="status">
                    Not granted to Chat and excluded: {selectedModelProfile.unavailable_tool_refs.join(", ")}.
                  </p>
                {/if}
              {:else}
                <p>Uses the default provider and every tool currently granted to Chat.</p>
              {/if}
            </div>
          </section>
        {/if}
      </div>
      <div class="composer-box">
        <div id="composer-tools" class="composer-tools" class:open={optionsOpen}>
          {#if !$activeChatThread?.identity_id && (usableAgentEngines.length > 0 || $activeChatThread?.chat_agent_engine_ref)}
            <div class="engine-choice">
              <label class="engine-select">
                <span>Agent engine</span>
                <select value={unavailableEngine ? "plain-llm" : (threadEngine ?? "plain-llm")} onchange={handleAgentEngineChange}>
                  <option value="plain-llm">Plain LLM</option>
                  {#each usableAgentEngines as engine}
                    <option value={engine.app_id}>{engine.display_name} / {engine.version}</option>
                  {/each}
                </select>
              </label>
              {#if !unavailableEngine && (threadEngine !== null || defaultEngine !== null)}
                <label class="engine-default">
                  <input
                    type="checkbox"
                    checked={threadEngine === defaultEngine}
                    onchange={handleDefaultEngineChange}
                  />
                  Use for new chats
                </label>
              {/if}
            </div>
          {/if}
          {#if $activeChatThread && speechProviders.length}
            {#key JSON.stringify([$activeChatThread.id, speechProviders.map(item => item.provider_app_id)])}
              <Dictation
                providers={speechProviders}
                insert={insertTranscript}
                onTalk={voiceProvider ? (listener, language) => {
                  talking = { threadId: $activeChatThread.id, listener, language };
                  optionsOpen = false;
                } : undefined}
              />
            {/key}
          {/if}
          {#if $activeChatThread}
            {#key `${$activeChatThread.resource_id}:${$activeChatThread.revision}:${threadPrincipal()}`}
              <!-- Extension contexts are init-only, so an identity change remounts too. -->
              <div class="composer-context">
                <ChatExtensionSlot pointName="thread-actions" {openCards} onToggleCard={toggleCard} context={{ thread_id: $activeChatThread.id, resource_id: $activeChatThread.resource_id, revision: $activeChatThread.revision }} />
                <ChatExtensionSlot pointName="thread-principal-actions" {openCards} onToggleCard={toggleCard} context={{ thread_id: $activeChatThread.id, resource_id: $activeChatThread.resource_id, revision: $activeChatThread.revision, principal: threadPrincipal() }} />
                <ChatExtensionSlot pointName="composer-context" {openCards} onToggleCard={toggleCard} context={{ thread_id: $activeChatThread.id, selection: "", request_id: `${$activeChatThread.id}:${$activeChatThread.revision}`.slice(0, 128) }} />
              </div>
            {/key}
          {/if}
        </div>
        {#if unavailableEngine}
          <p class="engine-notice" role="status">
            {#if $activeChatThread?.identity_id}
              This chat's identity uses {unavailableEngine.name}, which is not available. {unavailableEngine.reason}
            {:else}
              <strong>Using Plain LLM.</strong> {unavailableEngine.name} is not available. {unavailableEngine.reason}
            {/if}
            <button type="button" class="mini-btn ghost" onclick={() => currentTab.set("apps")}>Open Apps</button>
          </p>
        {:else if $activeChatThread?.chat_agent_engine_state?.status}
          <p class="engine-notice" role="status">
            <strong>{$activeChatThread.chat_agent_engine_state.status === "fallback" ? "Using Plain LLM." : $activeChatThread.chat_agent_engine_state.status}</strong>
            {#if $activeChatThread.chat_agent_engine_state.fallback_reason}
              {$activeChatThread.chat_agent_engine_state.fallback_reason}
            {/if}
          </p>
        {/if}
        <div class="composer-entry">
          <input
            bind:this={fileInput}
            type="file"
            accept={[...IMAGE_TYPES, ...DOCUMENT_EXTENSIONS].join(",")}
            multiple
            hidden
            onchange={(event) => {
              attachFiles([...(event.currentTarget.files ?? [])]);
              event.currentTarget.value = "";
            }}
          />
          <button
            type="button"
            class="attach-btn"
            disabled={!composerThreadId || !chatInstalled || identityDeleted}
            aria-label="Attach images or documents"
            title="Attach images or documents"
            onclick={() => fileInput?.click()}
          >
            <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true">
              <path d="M12 5v14M5 12h14" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" />
            </svg>
          </button>
          <textarea
            bind:this={composer}
            value={activeDraft.text}
            placeholder="Message Chat…"
            aria-label="chat message"
            onkeydown={handleComposerKeydown}
            onpaste={pasteFiles}
            oninput={(event) => {
              updateDraftText(event.currentTarget.value);
              resizeComposer();
            }}
            rows="1"
          ></textarea>
          <button
            type="submit"
            class="send-btn"
            disabled={activeThreadWorking || !chatInstalled || identityDeleted || !composerThreadId || composerIsEmpty || imagesBlocked || filesPending(composerThreadId) || activeDraft.contributions.some((contribution) => contribution.completeness === "unavailable" || (contribution.kind === "resource-ref" && contribution.lifecycle !== "accepted"))}
            aria-label="send message"
          >
            <svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true">
              <path d="M12 19V5M5 12l7-7 7 7" stroke="currentColor" stroke-width="2.2" fill="none" stroke-linecap="round" stroke-linejoin="round" />
            </svg>
          </button>
        </div>
      </div>
      {#if activeDraft.contributions.some((contribution) => contribution.completeness === "unavailable" || (contribution.kind === "resource-ref" && contribution.lifecycle !== "accepted"))}
        <p class="send-error" role="alert">Resolve unavailable resource references before sending.</p>
      {/if}
      {#if $tabDraftsAvailable}
        <label class="draft-recovery">
          <input type="checkbox" checked={$keepTabDrafts}
            onchange={(event) => configureTabDrafts(event.currentTarget.checked, $chatDrafts)} />
          Keep unsent text in this tab across reloads (Sign out erases it)
        </label>
        {#if $tabDraftError}
          <p role="alert" class="send-error">Tab storage unavailable. Copy important drafts before reloading.</p>
        {/if}
      {/if}
      <p class="composer-hint">Chat may make mistakes. Verify important information.</p>
    </form>
  </div>
</section>

<style>
  .chat {
    flex: 1;
    min-height: 0;
    margin: -1.2rem -1.35rem -1.35rem;
    display: grid;
    grid-template-columns: minmax(15rem, 19rem) minmax(0, 1fr);
    background: var(--color-surface-raised);
    overflow: hidden;
  }

  .threads {
    min-height: 0;
    border-right: 1px solid var(--color-border-subtle);
    background: var(--color-surface-muted);
    display: flex;
    flex-direction: column;
  }
  .threads-header {
    padding: 0.85rem 0.75rem 0.5rem;
  }
  .new-chat {
    width: 100%;
    display: flex;
    align-items: center;
    gap: 0.55rem;
    justify-content: center;
    border: 1px solid var(--color-border-subtle);
    border-radius: 12px;
    background: var(--color-surface-raised);
    color: var(--color-text);
    padding: 0.7rem 0.9rem;
    font-size: 0.92rem;
    font-weight: 600;
    cursor: pointer;
    transition: background 120ms ease, border-color 120ms ease;
  }
  .new-chat:hover {
    background: var(--color-surface-hover);
    border-color: var(--color-border-hover);
  }
  .mobile-list-toggle {
    display: none;
  }
  .thread-error {
    margin: 0 0.5rem 0.35rem;
    padding: 0.5rem 0.6rem;
    border: 1px solid var(--color-warning-border);
    border-radius: 10px;
    background: var(--color-warning-soft);
    color: var(--color-warning-text);
    font-size: 0.78rem;
    display: grid;
    gap: 0.35rem;
    justify-items: start;
  }
  .thread-list {
    min-height: 0;
    overflow-y: auto;
    padding: 0.5rem 0.5rem 0.75rem;
    display: flex;
    flex-direction: column;
    gap: 0.15rem;
  }
  .thread-item {
    position: relative;
    border-radius: 10px;
    transition: background 120ms ease;
  }
  .thread-item:hover {
    background: var(--color-surface-hover);
  }
  .thread-item.active {
    background: var(--color-surface-hover);
  }
  .thread-button {
    width: 100%;
    border: none;
    background: transparent;
    text-align: left;
    padding: 0.6rem 0.7rem;
    cursor: pointer;
    display: grid;
    gap: 0.15rem;
    padding-right: 3.4rem;
  }
  .thread-title {
    color: var(--color-text);
    font-size: 0.88rem;
    font-weight: 500;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .thread-working {
    display: inline-block;
    width: 0.45rem;
    height: 0.45rem;
    margin-left: 0.35rem;
    border-radius: 50%;
    background: var(--color-accent);
    vertical-align: middle;
    animation: thread-pulse 1.1s infinite ease-in-out;
  }
  @keyframes thread-pulse {
    0%,
    100% {
      opacity: 0.35;
    }
    50% {
      opacity: 1;
    }
  }
  /* Visually-hidden but screen-reader-readable text: the pulsing dot itself
     is aria-hidden and its `title` alone is not reliably announced. */
  .sr-only {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
  .thread-item.active .thread-time {
    color: var(--color-text-muted);
  }
  .thread-search {
    width: 100%;
    min-height: 2rem;
    border: 1px solid var(--color-border-strong);
    border-radius: 8px;
    padding: 0.3rem 0.6rem;
    background: var(--color-surface-raised);
    color: var(--color-text);
  }
  .thread-group {
    margin: 0.5rem 0.6rem 0.15rem;
    font-size: 0.72rem;
    font-weight: 700;
    color: var(--color-text-muted);
  }
  .all-titles {
    align-self: start;
    margin-left: 0.6rem;
  }
  :global(::highlight(chat-search)) {
    background-color: var(--color-warning-soft);
    color: var(--color-text);
  }
  .no-match,
  .rename-hint {
    margin: 0.25rem 0.6rem;
    font-size: 0.78rem;
    color: var(--color-text-muted);
  }
  .conversation-title {
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .header-right {
    flex-shrink: 0;
  }
  .thread-time {
    color: var(--color-text-faint);
    font-size: 0.72rem;
  }
  .thread-actions {
    position: absolute;
    top: 50%;
    right: 0.4rem;
    transform: translateY(-50%);
    display: flex;
    gap: 0.1rem;
    opacity: 0;
    transition: opacity 120ms ease;
  }
  .thread-item:hover .thread-actions,
  .thread-item:focus-within .thread-actions,
  .thread-item.active .thread-actions {
    opacity: 1;
  }
  @media (hover: none), (pointer: coarse) {
    .thread-actions {
      opacity: 1;
    }
  }
  .thread-item input {
    width: 100%;
    border: 1px solid var(--color-border-hover);
    border-radius: 8px;
    padding: 0.5rem 0.6rem;
    font-size: 0.88rem;
    background: var(--color-surface-raised);
  }
  .thread-rename {
    display: grid;
    gap: 0.45rem;
    padding: 0.45rem;
  }
  .thread-rename-actions,
  .thread-confirm-actions {
    display: flex;
    gap: 0.35rem;
  }
  .mini-btn {
    border: 1px solid var(--color-border-hover);
    border-radius: 999px;
    background: var(--color-surface-raised);
    color: var(--color-text);
    padding: 0.25rem 0.6rem;
    /* The 0.72rem type would otherwise leave this box under the WCAG 2.5.8
       24x24 floor; these are the rename/delete confirm controls, where a
       mis-tap is a destructive action. */
    min-height: 2rem;
    font-size: 0.72rem;
    font-weight: 600;
    cursor: pointer;
  }
  .mini-btn.ghost {
    color: var(--color-text-soft);
  }
  .mini-btn.danger {
    border-color: var(--color-warning-border);
    background: var(--color-warning-soft);
    color: var(--color-warning-text);
  }
  .thread-confirm-delete {
    display: grid;
    gap: 0.4rem;
    padding: 0 0.7rem 0.6rem;
    color: var(--color-text-soft);
    font-size: 0.75rem;
  }
  .icon-btn {
    border: none;
    background: transparent;
    color: var(--color-text-soft);
    width: 1.7rem;
    height: 1.7rem;
    border-radius: 7px;
    display: grid;
    place-items: center;
    cursor: pointer;
  }
  .icon-btn:hover {
    background: var(--color-surface-hover);
    color: var(--color-text);
  }
  .icon-btn.danger:hover {
    background: var(--color-danger-soft);
    color: var(--color-danger-text);
  }

  .conversation {
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
    background: var(--color-surface-raised);
  }
  .conversation-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex: none;
    flex-wrap: wrap;
    gap: 0.5rem 1rem;
    padding: 0.85rem 1.25rem;
    border-bottom: 1px solid var(--color-border-subtle);
    min-height: 3.4rem;
    box-sizing: border-box;
  }
  .conversation-header h2 {
    flex: 1 1 10rem;
    min-width: 0;
    margin: 0;
    font-size: 0.98rem;
    font-weight: 600;
    color: var(--color-text);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .conversation-title {
    flex: 1 1 16rem;
    min-width: 0;
    display: grid;
    gap: 0.18rem;
  }
  .active-identity {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 0.2rem 0.45rem;
    min-width: 0;
  }
  .identity-name {
    min-width: 0;
    overflow-wrap: anywhere;
    color: var(--color-text-muted);
    font-size: 0.8rem;
    font-weight: 600;
  }
  .identity-binding {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 0.5rem;
    padding: 0.55rem 1.25rem;
    border-bottom: 1px solid var(--color-border-subtle);
    background: var(--color-surface-muted);
    color: var(--color-text-muted);
    font-size: 0.78rem;
  }
  .identity-binding label { font-weight: 700; color: var(--color-text); }
  .identity-binding select {
    min-width: min(100%, 14rem);
    border: 1px solid var(--color-border-strong);
    border-radius: 0.4rem;
    background: var(--color-surface-raised);
    color: var(--color-text);
    padding: 0.35rem 0.5rem;
    font: inherit;
  }
  .binding-note { color: var(--color-text-faint); }
  .pinned-setup {
    margin: 0;
    color: var(--color-text-muted);
    font-size: 0.78rem;
    overflow-wrap: anywhere;
  }
  .identity-error { margin: 0; padding: 0.5rem 1.25rem; color: var(--color-danger-text); font-size: 0.8rem; }
  .header-right {
    display: flex;
    align-items: center;
    gap: 0.6rem;
    flex: 0 1 auto;
    flex-wrap: wrap;
    justify-content: flex-end;
  }
  .elapsed {
    font-variant-numeric: tabular-nums;
  }
  .tools-toggle {
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
    border: 1px solid var(--color-border-strong);
    border-radius: 999px;
    background: var(--color-surface-raised);
    color: var(--color-text);
    padding: 0.35rem 0.7rem;
    font-size: 0.8rem;
    cursor: pointer;
  }
  .tools-toggle:hover {
    background: var(--color-surface-muted);
  }
  .tools-toggle svg {
    transition: transform 160ms ease;
  }
  .tools-toggle svg.open {
    transform: rotate(180deg);
  }

  .tools-inspector {
    min-height: 0;
    max-height: min(50vh, 30rem);
    max-height: min(50dvh, 30rem);
    overflow-y: auto;
    overscroll-behavior: contain;
    padding: 0.65rem 1.25rem;
    border-bottom: 1px solid var(--color-border-subtle);
    background: var(--color-surface-muted);
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }
  .activity-banner {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.8rem;
    padding: 0.6rem 1.25rem;
    border-bottom: 1px solid var(--color-border-subtle);
    background: var(--color-accent-soft);
    color: var(--color-accent-text);
    font-size: 0.82rem;
  }
  .activity-banner.waiting {
    background: var(--color-warning-soft);
    color: var(--color-warning-text);
  }
  .activity-banner strong {
    font-size: 0.8rem;
  }
  .cancel-run {
    border: 1px solid currentColor;
    border-radius: 999px;
    background: transparent;
    color: inherit;
    min-height: 1.75rem;
    padding: 0.25rem 0.65rem;
  }
  .tool-group {
    display: flex;
    flex-direction: column;
    align-items: stretch;
    gap: 0.4rem;
  }
  .tool-group + .tool-group {
    margin-top: 0.75rem;
  }
  .tool-group-label {
    color: var(--color-text-faint);
    font-size: 0.78rem;
    font-weight: 600;
    margin: 0;
  }
  .tool-rows {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .tool-row {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    gap: 0.15rem 0.75rem;
    padding: 0.4rem 0;
    border-top: 1px solid var(--color-border-subtle);
    font-size: 0.82rem;
    overflow-wrap: anywhere;
  }
  .tool-row p,
  .tool-row details {
    grid-column: 1 / -1;
    margin: 0;
  }
  .tool-row summary {
    width: fit-content;
    min-height: 1.5rem;
    cursor: pointer;
    color: var(--color-text-soft);
  }
  .tool-state {
    justify-self: end;
    color: var(--color-success-text);
  }
  .tool-state.notify {
    color: var(--color-accent-text);
  }
  .tool-state.approval {
    color: var(--color-warning-text);
  }
  .inline-layer {
    min-width: 0;
    display: grid;
    gap: 0.2rem;
    padding: 0.5rem 0.65rem;
    border: 1px solid var(--color-border-subtle);
    border-radius: 0.65rem;
    font-size: 0.8rem;
    overflow-wrap: anywhere;
  }
  .receipt-hash code {
    overflow-wrap: anywhere;
  }
  .inline-layer pre,
  .prompt-receipt pre,
  .receipt-layer pre {
    max-width: 100%;
    margin: 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .tools-empty {
    margin: 0;
    color: var(--color-text-faint);
    font-size: 0.82rem;
  }
  .log-shell {
    position: relative;
    flex: 1;
    min-height: 0;
  }
  .log {
    height: 100%;
    min-height: 0;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
  }
  .composer-warning {
    width: 100%;
    max-width: 46rem;
    margin: 0;
    font-size: 0.85rem;
    color: var(--color-warning-text);
  }
  .import-note {
    margin: 0;
    font-size: 0.82rem;
    color: var(--color-text-muted);
  }
  .message-stack {
    min-width: 0;
  }
  .prompt-receipt {
    width: min(100%, 48rem);
    min-width: 0;
    margin: 0 auto 0.7rem;
    padding-inline: 1rem;
    color: var(--color-text-muted);
    font-size: 0.78rem;
  }
  .prompt-receipt summary {
    width: fit-content;
    min-height: 1.75rem;
    cursor: pointer;
    color: var(--color-text-soft);
  }
  .receipt-meta {
    overflow-wrap: anywhere;
  }
  .receipt-layer {
    min-width: 0;
    margin-top: 0.65rem;
    padding: 0.65rem;
    border: 1px solid var(--color-border-subtle);
    border-radius: 0.65rem;
    display: grid;
    gap: 0.35rem;
  }
  .injected-context-source {
    min-width: 0;
    display: grid;
    gap: 0.2rem;
    padding-block: 0.35rem;
    border-block-start: 1px solid var(--color-border-subtle);
    overflow-wrap: anywhere;
  }
  .injected-context-receipt pre {
    max-height: min(40dvh, 24rem);
    overflow: auto;
  }
  .jump-to-bottom {
    position: absolute;
    left: 50%;
    bottom: 1rem;
    transform: translateX(-50%);
    border: 1px solid var(--color-border-hover);
    border-radius: 999px;
    background: var(--color-surface-raised);
    color: var(--color-text);
    padding: 0.45rem 0.8rem;
    font-size: 0.78rem;
    font-weight: 600;
    box-shadow: 0 8px 20px var(--color-shadow-strong);
    cursor: pointer;
  }
  .jump-to-bottom:hover {
    background: var(--color-surface-raised);
    border-color: var(--color-border-hover);
  }
  .empty-state {
    margin: auto;
    width: 100%;
    max-width: 46rem;
    padding: 2rem 1.25rem;
    display: grid;
    gap: 2rem;
    justify-items: center;
    text-align: center;
  }
  .greeting {
    display: grid;
    gap: 0.6rem;
    justify-items: center;
  }
  .greeting-avatar {
    width: 3rem;
    height: 3rem;
    border-radius: 50%;
    display: grid;
    place-items: center;
    background: linear-gradient(135deg, var(--color-accent), var(--color-accent-strong));
    color: var(--color-accent-contrast);
  }
  .greeting h1 {
    margin: 0;
    font-size: clamp(1.35rem, 1.1rem + 1.2vw, 1.7rem);
    font-weight: 600;
    color: var(--color-text);
    letter-spacing: -0.01em;
  }
  .greeting p {
    margin: 0;
    color: var(--color-text-soft);
    font-size: 0.95rem;
  }
  .suggestions {
    display: grid;
    /* Intrinsic: as many columns as fit, down to one, no breakpoint. */
    grid-template-columns: repeat(auto-fit, minmax(min(100%, 12rem), 1fr));
    gap: 0.75rem;
    width: 100%;
  }
  .suggestion {
    border: 1px solid var(--color-border-subtle);
    border-radius: 14px;
    background: var(--color-surface-raised);
    padding: 0.9rem 1rem;
    text-align: left;
    cursor: pointer;
    display: grid;
    gap: 0.25rem;
    transition: background 120ms ease, border-color 120ms ease;
  }
  .suggestion:hover {
    background: var(--color-surface-muted);
    border-color: var(--color-border-hover);
  }
  .suggestion-title {
    color: var(--color-text);
    font-weight: 600;
    font-size: 0.9rem;
  }
  .suggestion-sub {
    color: var(--color-text-faint);
    font-size: 0.78rem;
  }

  .messages {
    width: 100%;
    max-width: 46rem;
    margin: 0 auto;
    padding: 1.5rem 1.25rem 1rem;
    display: flex;
    flex-direction: column;
    gap: 1.4rem;
  }

  .composer {
    outline: none;
    border-top: 1px solid var(--color-border-subtle);
    padding: 0.85rem 1.25rem 1rem;
    background: var(--color-surface-raised);
    display: grid;
    justify-items: center;
    gap: 0.4rem;
  }
  .composer-box {
    width: 100%;
    max-width: 46rem;
    display: grid;
    gap: 0.4rem;
    border: 1px solid var(--color-border-hover);
    border-radius: 26px;
    padding: 0.5rem 0.5rem 0.5rem 1.1rem;
    background: var(--color-surface-raised);
    transition: border-color 120ms ease, box-shadow 120ms ease;
  }
  .composer-entry {
    min-width: 0;
    display: flex;
    align-items: flex-end;
    gap: 0.5rem;
  }
  .attach-btn {
    flex-shrink: 0;
    width: 2.5rem;
    height: 2.5rem;
    display: grid;
    place-items: center;
    margin-inline-start: -0.6rem;
    padding: 0;
    border: none;
    border-radius: 50%;
    background: transparent;
    color: var(--color-text-muted);
    cursor: pointer;
  }
  .attach-btn:hover:not(:disabled) {
    background: var(--color-accent-soft);
    color: var(--color-accent-text);
  }
  .attach-btn:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .dragging .composer-box {
    border-color: var(--color-accent);
    background: var(--color-accent-soft);
  }
  .provider-setup {
    width: 100%;
    max-width: 46rem;
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 0.55rem 0.85rem;
    padding: 0.6rem 0.75rem;
    border: 1px solid var(--color-accent-border);
    border-radius: 12px;
    background: var(--color-accent-soft);
    color: var(--color-accent-text);
    font-size: 0.82rem;
  }
  .provider-setup button {
    min-height: 2rem;
    border: 1px solid var(--color-accent);
    border-radius: 999px;
    padding: 0.3em 0.8em;
    background: var(--color-accent);
    color: var(--color-accent-contrast);
    font: inherit;
    font-weight: 600;
    cursor: pointer;
  }
  .draft-contexts {
    width: 100%;
    max-width: 46rem;
    display: flex;
    flex-wrap: nowrap;
    gap: 0.45rem;
    overflow-x: auto;
    scrollbar-width: thin;
  }
  .draft-context-chip {
    flex: 0 0 auto;
    min-width: 0;
    max-width: min(100%, 22rem);
    display: inline-flex;
    align-items: center;
    gap: 0.45rem;
    border: 1px solid var(--color-accent-border);
    border-radius: 12px;
    background: var(--color-accent-soft);
    color: var(--color-accent-text);
    padding: 0.35rem 0.4rem 0.35rem 0.65rem;
    font-size: 0.75rem;
  }
  .profile-select {
    display: grid;
    gap: 0.25rem;
    width: min(100%, 18rem);
  }
  .profile-select span {
    color: var(--color-text-faint);
    font-size: 0.72rem;
    font-weight: 600;
  }
  .profile-select select {
    width: 100%;
    min-width: 0;
    border: 1px solid var(--color-border-hover);
    border-radius: 12px;
    background: var(--color-surface-raised);
    color: var(--color-text);
    padding: 0.45rem 0.65rem;
  }
  .composer-options {
    width: 100%;
    min-width: 0;
    display: grid;
    justify-items: center;
    gap: 0.4rem;
  }
  .options-toggle {
    display: none;
  }
  /* In a small window these controls would leave no room for the messages. */
  @media (max-width: 40em), (max-height: 34em) {
    .composer:has(:is(.composer-options, .composer-tools) :global(:is(select, button, iframe))) .options-toggle {
      display: inline-flex;
      align-items: center;
      justify-self: start;
    }
    .composer:has(:is(.composer-options, .composer-tools) :global(:is(select, button, iframe))) :is(.composer-options, .composer-tools):not(.open) {
      display: none;
    }
    :is(.composer-options, .composer-tools).open {
      max-height: 40vh;
      overflow-y: auto;
    }
  }
  /* One row for whatever is available: engine, dictation and a button for each
     app card. They shrink before they wrap; an open card takes the full width. */
  .composer-tools {
    --label-height: 1rem;
    min-width: 0;
    padding-inline-end: 0.6rem;
    display: flex;
    flex-wrap: wrap;
    align-items: flex-start;
    gap: 0.4rem 0.6rem;
    line-height: var(--label-height);
  }
  .composer-tools:not(:has(:global(:is(select, button, iframe, p)))) {
    display: none;
  }
  .engine-choice {
    flex: 1 1 6.5rem;
    min-width: 0;
    max-width: 10rem;
    display: grid;
    gap: 0.25rem;
  }
  .engine-select,
  .engine-default {
    min-width: 0;
    color: var(--color-text-faint);
    font-size: 0.72rem;
    font-weight: 600;
  }
  .engine-select {
    display: grid;
    gap: 0.15rem;
  }
  .engine-default {
    display: flex;
    align-items: center;
    gap: 0.4rem;
    min-height: 1.5rem;
  }
  .engine-default input {
    width: auto;
    margin: 0;
  }
  .engine-select select {
    width: 100%;
    min-width: 0;
    min-height: 2rem;
    border: 1px solid var(--color-border-hover);
    border-radius: 12px;
    background: var(--color-surface-raised);
    color: var(--color-text);
    padding: 0.3rem 0.5rem;
  }
  .composer-tools > :global(.dictation) {
    flex: 1 1 13rem;
    min-width: 0;
    max-width: max-content;
    margin: 0;
  }
  /* Its controls have no label above them; line them up with those that do. */
  .composer-tools:has(:global(:is(.engine-choice, .card-toggle))) > :global(.dictation) {
    margin-top: calc(var(--label-height) + 0.15rem);
  }
  .composer-tools > :global(.dictation > select) {
    flex: 1 1 4rem;
    min-width: 0;
  }
  .composer-context {
    display: contents;
  }
  .composer-context > :global(.card-toggle) {
    flex: 1 1 6rem;
    max-width: max-content;
  }
  .composer-context > :global(.extension-slot),
  .composer-context > :global(.extension-error) {
    order: 1;
    flex: 1 1 100%;
    min-width: 0;
    margin-top: 0;
  }
  .model-profile-choice {
    width: min(100%, 46rem);
    display: flex;
    align-items: end;
    justify-content: center;
    gap: 0.75rem;
    flex-wrap: wrap;
  }
  .engine-notice {
    width: min(100%, 46rem);
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 0.25rem 0.5rem;
    margin: 0;
    color: var(--color-text-muted);
    font-size: 0.8rem;
  }
  .model-profile-help {
    flex: 1 1 18rem;
    max-width: 32rem;
    color: var(--color-text-muted);
    font-size: 0.78rem;
    line-height: 1.45;
  }
  .model-profile-help p {
    margin: 0;
  }
  .model-profile-help .profile-warning {
    color: var(--color-warning-text);
  }
  .draft-context-chip strong {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--color-text);
    font-size: 0.8rem;
  }
  .composer-box:focus-within {
    border-color: var(--color-accent);
    box-shadow: 0 2px 10px var(--color-shadow-soft);
  }
  .draft-recovery {
    display: flex;
    align-items: center;
    min-height: 1.75rem;
    gap: 0.4rem;
    font-size: 0.875rem;
    color: var(--color-text-muted);
  }
  textarea {
    flex: 1;
    min-width: 0;
    border: none;
    outline: none;
    resize: none;
    background: transparent;
    font: inherit;
    font-size: 0.96rem;
    line-height: 1.5;
    color: var(--color-text);
    max-height: 11rem;
    padding: 0.45rem 0;
  }
  textarea::placeholder {
    color: var(--color-text-faint);
  }
  .send-btn {
    flex-shrink: 0;
    width: 2.5rem;
    height: 2.5rem;
    border: none;
    border-radius: 50%;
    background: var(--color-text);
    color: var(--color-accent-contrast);
    display: grid;
    place-items: center;
    cursor: pointer;
    transition: background 120ms ease, opacity 120ms ease;
  }
  .send-btn:hover:not(:disabled) {
    background: var(--color-accent-strong);
  }
  .send-btn:disabled {
    background: var(--color-border-hover);
    color: var(--color-accent-contrast);
    cursor: default;
  }
  .composer-hint {
    margin: 0;
    color: var(--color-text-faint);
    font-size: 0.72rem;
  }
  .send-error {
    width: 100%;
    max-width: 46rem;
    margin: 0;
    padding: 0.55rem 0.8rem;
    border: 1px solid var(--color-warning-border);
    border-radius: 12px;
    background: var(--color-warning-soft);
    color: var(--color-warning-text);
    font-size: 0.82rem;
  }

  @media (max-width: 69em) {
    .chat {
      grid-template-columns: 15rem minmax(0, 1fr);
    }
  }
  /* Shrink the thread list before the conversation, so narrow windows do
     not scroll horizontally earlier than necessary. */
  @media (max-width: 56em) {
    .chat {
      grid-template-columns: minmax(10rem, 12rem) minmax(0, 1fr);
    }
  }
  /* Short viewports, such as 400% zoom: keep a usable height and let the page
     scroll instead of clipping the composer. */
  @media (max-height: 30em) {
    .chat {
      min-height: 36rem;
    }
  }
  /* Phone-width: stack. The thread list becomes a horizontal strip above
     the conversation so the conversation keeps the full width. */
  @media (max-width: 40em) {
    .chat {
      grid-template-columns: minmax(0, 1fr);
      grid-template-rows: auto minmax(0, 1fr);
    }
    .threads {
      flex-direction: row;
      align-items: center;
      flex-wrap: wrap;
      border-right: none;
      border-bottom: 1px solid var(--color-border-subtle);
    }
    .thread-error {
      order: 1;
      flex-basis: 100%;
      margin: 0 0.6rem 0.4rem;
    }
    .threads-header {
      flex-shrink: 0;
      padding: 0.5rem 0.4rem 0.5rem 0.6rem;
    }
    .thread-list {
      flex-direction: row;
      align-items: center;
      overflow-x: auto;
      overflow-y: hidden;
      padding: 0.5rem 0.6rem 0.5rem 0.2rem;
      gap: 0.3rem;
    }
    .thread-item {
      flex: 0 0 auto;
      max-width: 13rem;
    }
    .conversation-header,
    .composer,
    .tools-inspector,
    .activity-banner {
      padding-inline: 0.85rem;
    }
  }
  @media (max-width: 30em) {
    .threads {
      position: relative;
      flex-wrap: wrap;
      gap: 0.35rem;
      padding: 0.45rem 0.6rem;
    }
    .threads-header {
      padding: 0;
    }
    .new-chat,
    .mobile-list-toggle {
      min-height: 2.75rem;
      border: 1px solid var(--color-border-subtle);
      border-radius: 10px;
      background: var(--color-surface-raised);
      color: var(--color-text);
      padding: 0.55rem 0.7rem;
      font: inherit;
      font-size: 0.84rem;
      font-weight: 600;
    }
    .mobile-list-toggle {
      display: block;
    }
    .thread-list {
      display: none;
      flex: 1 0 100%;
      max-height: 12rem;
      overflow-y: auto;
      padding: 0.25rem 0;
    }
    .thread-list.mobile-open {
      display: flex;
      flex-direction: column;
      align-items: stretch;
    }
    .thread-list.searching {
      max-height: 60vh;
      max-height: 60dvh;
    }
    .thread-item {
      width: 100%;
      max-width: none;
    }
    .conversation-header,
    .composer,
    .tools-inspector,
    .activity-banner,
    .messages {
      padding-inline: 0.65rem;
    }
    .conversation-header {
      gap: 0.5rem;
    }
    .header-right {
      width: 100%;
      justify-content: flex-start;
    }
    .composer-box {
      border-radius: 1rem;
    }
  }
  /* While typing above a phone keyboard, the conversation and the composer
     matter more than controls that return with the full height. Limited to
     touch, so keyboard users at high zoom keep every control in tab order. */
  @media (pointer: coarse) {
    @container shell (max-height: 30em) {
      .chat:has(.composer:focus-within) {
        min-height: 0;
        grid-template: minmax(0, 1fr) / minmax(0, 1fr);
      }
      .chat:has(.composer:focus-within) :is(.threads, .conversation-header, .identity-binding, .draft-recovery, .composer-hint) {
        display: none;
      }
      .composer:focus-within {
        padding-block: 0.4rem;
      }
      .composer:focus-within textarea {
        max-height: min(5rem, 100cqh - 1rem);
        /* The inline value was chosen for the taller limit above. */
        overflow-y: auto !important;
      }
    }
    /* A phone on its side keeps little more than one line above its keyboard. */
    @container shell (max-height: 10em) {
      .chat .composer:focus-within .options-toggle,
      .chat .composer:has(textarea:focus) :is(.composer-options, .composer-tools) {
        display: none;
      }
      .composer:focus-within,
      .composer:focus-within .composer-box {
        padding-block: 0.1rem;
      }
    }
  }
</style>
