<script lang="ts">
  import { onDestroy, tick } from "svelte";
  import { commentOperation } from "./commentOperation";
  import type { ChatMessageView, JsonObject } from "$lib/api";
  import AttachedDocument from "$lib/chat/AttachedDocument.svelte";
  import AttachedImage from "$lib/chat/AttachedImage.svelte";
  import AttachedFile from "$lib/chat/AttachedFile.svelte";
  import { documentsOf, filesOf, imagesOf } from "$lib/chat/documents";
  import ArtifactInlineCard from "$lib/chat/ArtifactInlineCard.svelte";
  import PermissionProposalCard from "$lib/chat/PermissionProposalCard.svelte";
  import { copiedText } from "$lib/chat/formula";
  import { renderMarkdown } from "$lib/chat/markdown";
  import { chatRemedy } from "$lib/chat/chatRemedy";
  import { openAppPermissions, openAppSettings, openUsage } from "$lib/stores/navigation";
  import RetrievedSources from "$lib/chat/RetrievedSources.svelte";
  import { documentSources, linkSources, searchSources, unreadSources } from "$lib/chat/searchSources";
  import ChatExtensionSlot from "$lib/chat/ChatExtensionSlot.svelte";
  import {
    MAX_TEXT_COMMENT_CHARACTERS,
    parseTextMarks,
    readingOpportunityEvent,
    renderMarkdownWithMarks,
    textSelectionEvent,
    type TextSelectionRange,
  } from "$lib/chat/messageAnnotations";
  import {
    commentDeleteRequest,
    commentEditorFor,
    commentSaveRequest,
    commentTargetsForSegment,
    commentWriteResult,
    failComment,
    markCovering,
    markedSegment,
    messagePartOffsets,
    renderedMarkRanges,
    selectionCommentTargets,
    selectionMarkActions,
    selectionRanges,
    sortedAnnotators,
    textOffset,
    withoutAnnotator,
    type CommentEditor,
    type CommentTarget,
    type CommentWrite,
    type TextAnnotations,
  } from "$lib/chat/annotationController";
  import type { ReadingOpportunityReport } from "$lib/chat/chatReadingOpportunity";
  import { splitMessageParts } from "$lib/chat/messageParts";
  import KestralMark from "$lib/shell/KestralMark.svelte";
  import LoadingIndicator from "$lib/shell/LoadingIndicator.svelte";
  import {
    chatArtifactCards,
    chatPermissionProposals,
    isRunAvailable,
  } from "$lib/provenance/sessionReferences";
  import { artifacts, artifactsLoaded } from "$lib/stores/artifacts";
  import CreatedFiles from "$lib/stuff/CreatedFiles.svelte";
  import { createdFiles } from "$lib/stuff/createdFiles";
  import { openActivity, openArtifact } from "$lib/stores/navigation";
  import { currentTab, records, recordsLoaded } from "$lib/stores/hostState";

  interface Props {
    message: ChatMessageView;
    /** Attaches a picture of this message to the next one. */
    onAttach?: (file: File) => void;
    threadId?: string;
    threadResourceId?: string;
    assistantMessageNumber?: number;
    showMetadata?: boolean;
    showThinking?: boolean;
    /// Offered only for the latest turn when it was interrupted. Sending it
    /// again is the owner's explicit choice; nothing is replayed by itself.
    onSendAgain?: () => void;
    /// Who needs the permission a refused reply lacked: Chat or its identity.
    permissionHolder?: string;
    /// Offered on the latest reply an agent engine failed to produce.
    onRetryPlain?: () => void;
    /// Each offered only where it applies to the latest turn.
    onRetry?: () => void;
    onEdit?: () => void;
    onContinue?: () => void;
    /** Starts or stops reading this message aloud. */
    onReadAloud?: () => void;
    /** Keeps the message in every request, or stops that. */
    onPin?: () => void;
    pinned?: boolean;
    beingRead?: boolean;
    /// Chat's single observation controller. A message registers its rendered
    /// body and forwards the aggregates it receives to the asking extension;
    /// it never observes anything itself.
    readingObservation?: {
      register: (
        messageId: string,
        element: HTMLElement,
        deliver: (report: ReadingOpportunityReport) => void,
      ) => void;
      unregister: (messageId: string) => void;
      setRequested: (messageId: string, requested: boolean) => void;
    };
    /// The agent engine that produced an assistant reply, when one did.
    authorName?: string | null;
    /** Why this reply stopped part-way; shown as part of it. */
    incompleteNote?: string | null;
  }

  let {
    message,
    onAttach,
    authorName = null,
    threadId = "",
    threadResourceId = "",
    assistantMessageNumber = 1,
    showMetadata = false,
    showThinking = false,
    onSendAgain,
    permissionHolder = "chat",
    onRetryPlain,
    onRetry,
    onEdit,
    onContinue,
    onReadAloud,
    onPin,
    pinned = false,
    beingRead = false,
    incompleteNote = null,
    readingObservation,
  }: Props = $props();

  const sources = $derived($artifactsLoaded ? searchSources(message, $artifacts) : null);
  const unread = $derived($artifactsLoaded ? unreadSources(message, $artifacts) : []);
  const withSources = (html: string) => (sources ? linkSources(html, sources) : html);
  const documents = $derived($artifactsLoaded ? documentSources(message, $artifacts) : []);
  const created = $derived($artifacts
    .filter((artifact) => message.artifact_ids.includes(artifact.artifact_id))
    .flatMap((artifact) => createdFiles(artifact) ?? []));
  const artifactCards = $derived(
    chatArtifactCards(message, $artifactsLoaded, $artifacts, showMetadata)
      .filter((card) => !created.some(({ artifactId }) => artifactId === card.id)),
  );
  const permissionProposals = $derived(
    chatPermissionProposals(message, $artifactsLoaded, $artifacts),
  );
  const copyable = $derived(
    (message.role === "user" || message.role === "assistant")
      && message.status !== "pending"
      && message.text.trim() !== "",
  );
  let copyState = $state<"idle" | "copied" | "failed">("idle");

  async function copyText(text: string): Promise<boolean> {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      return false;
    }
  }

  async function copyMessage() {
    copyState = (await copyText(message.text)) ? "copied" : "failed";
    setTimeout(() => (copyState = "idle"), 2000);
  }

  function copySelection(event: ClipboardEvent) {
    const text = copiedText(window.getSelection());
    if (text === null || !event.clipboardData) return;
    event.clipboardData.setData("text/plain", text);
    event.preventDefault();
  }

  /** The renderer puts a copy button in every code block. */
  async function copyCode(event: MouseEvent) {
    const button = event.target instanceof Element ? event.target.closest<HTMLElement>(".copy-code") : null;
    const code = button?.nextElementSibling?.textContent;
    if (!button || code === null || code === undefined) return;
    button.dataset.state = (await copyText(code)) ? "copied" : "failed";
    setTimeout(() => delete button.dataset.state, 2000);
  }

  const runAvailable = $derived(isRunAvailable($recordsLoaded, $records, message.run_id));

  const parts = $derived(message.role === "assistant" ? splitMessageParts(message.text) : []);
  const partOffsets = $derived(messagePartOffsets(parts));

  let textMarks = $state<Record<string, TextAnnotations>>({});
  let messageBody = $state<HTMLElement | null>(null);
  let selectionActionsElement = $state<HTMLElement | null>(null);
  let selectedRanges = $state<TextSelectionRange[]>([]);
  let selectedCommentTargets = $state<CommentTarget[]>([]);
  let commentEditor = $state<CommentEditor | null>(null);
  let commentInputElement = $state<HTMLTextAreaElement | null>(null);
  let commentReturnFocus: HTMLElement | null = null;
  const commentWrite = commentOperation(failPendingComment);
  let selectionStartedHere = false;
  let extensionSlot = $state<
    { sendExtensionEvent: (extensionKey: string, payload: JsonObject) => boolean } | undefined
  >();

  // The host owns the original text. A compatible, explicitly installed
  // presenter may replace its *visual* rendering only while its frame has
  // completed the ready handshake and its latest valid state claims the
  // message. Uninstall, invalid state, a reload, a failed load, and a hung
  // frame all restore native Markdown.
  let presentationClaimKey = $state<string | null>(null);
  let presentationReadyKey = $state<string | null>(null);
  let originalVisible = $state(false);
  const presentationActive = $derived(
    presentationClaimKey !== null && presentationClaimKey === presentationReadyKey,
  );
  let presentationSlot = $state<
    { sendExtensionEvent: (extensionKey: string, payload: JsonObject) => boolean } | undefined
  >();

  function isPresentationClaim(payload: JsonObject): boolean {
    return payload.kind === "message-presentation" && payload.contract === 1 && payload.handled === true;
  }

  function handlePresentationState(
    key: string,
    _appId: string,
    _appName: string,
    payload: JsonObject,
  ): void {
    if (isPresentationClaim(payload)) {
      // Remembered, but honoured only once this frame is ready.
      presentationClaimKey = key;
    } else {
      // `handled: false` and anything this contract cannot read both withdraw
      // a previous claim; the frame itself stays live.
      withdrawPresentationClaim(key);
    }
  }

  function handlePresentationStatus(key: string, status: "loading" | "ready" | "error"): void {
    if (status === "ready") {
      presentationReadyKey = key;
      return;
    }
    // A reloading or failed frame is no longer the one that made a claim.
    handlePresentationRemoved(key);
  }

  function withdrawPresentationClaim(key: string): void {
    if (presentationClaimKey !== key) return;
    presentationClaimKey = null;
    originalVisible = false;
  }

  function handlePresentationRemoved(key: string): void {
    if (presentationReadyKey === key) presentationReadyKey = null;
    withdrawPresentationClaim(key);
  }

  function toggleOriginal(): void {
    originalVisible = !originalVisible;
    if (originalVisible && presentationClaimKey) {
      // The extension must not continue claiming details were definitely
      // hidden if the canonical uncollapsed response is revealed.
      presentationSlot?.sendExtensionEvent(presentationClaimKey, {
        kind: "message-source-revealed", contract: 1,
      });
    }
  }

  const annotators = $derived(sortedAnnotators(textMarks));
  const selectionActions = $derived(selectionMarkActions(annotators, selectedRanges));
  const selectionCommentActions = $derived(selectionCommentTargets(annotators, selectedRanges));

  function handleExtensionState(
    extensionKey: string,
    appId: string,
    appName: string,
    payload: JsonObject,
  ): void {
    const marks = parseTextMarks(payload, parts);
    if (!marks) {
      // The owner replaced valid state with something this contract cannot
      // read. Keeping the previous marks would leave the user looking at
      // annotations their app no longer claims.
      handleInvalidExtensionState(extensionKey);
      return;
    }
    textMarks = { ...textMarks, [extensionKey]: { ...marks, appId, appName } };
    const result = commentWriteResult(commentEditor, extensionKey, marks);
    if (!result || !commentWrite.matches(extensionKey, marks.commentOperation!.id)) return;
    if (result.status === "completed") {
      closeCommentEditor();
    } else {
      commentWrite.clear();
      failPendingComment(result.reason);
    }
  }

  function handleInvalidExtensionState(extensionKey: string): void {
    textMarks = withoutAnnotator(textMarks, extensionKey);
  }

  /// Forward one bounded aggregate to every extension that asked for it. The
  /// report carries no geometry, so nothing here can leak scroll position.
  function deliverReadingReport(report: ReadingOpportunityReport): void {
    for (const [extensionKey, annotation] of annotators) {
      if (!annotation.observeReadingOpportunity) continue;
      extensionSlot?.sendExtensionEvent(
        extensionKey,
        readingOpportunityEvent({
          sessionId: report.sessionId,
          qualifiedVisibleMs: report.qualifiedVisibleMs,
          exposedMask: report.exposedMask,
          firstQualifiedAt: report.firstQualifiedAt,
          lastQualifiedAt: report.lastQualifiedAt,
          final: report.final,
        }),
      );
    }
  }

  const observationRequested = $derived(
    annotators.some(([, annotation]) => annotation.observeReadingOpportunity),
  );

  $effect(() => {
    const observation = readingObservation;
    const element = messageBody;
    if (!observation || !element || message.role !== "assistant") return;
    observation.register(message.id, element, deliverReadingReport);
    return () => observation.unregister(message.id);
  });

  $effect(() => {
    readingObservation?.setRequested(message.id, observationRequested);
  });

  function handleExtensionRemoved(extensionKey: string): void {
    // The frame that owed us a reply is gone; nothing will resolve a write
    // that was still in flight, so release the editor instead of leaving it
    // pending on an app that no longer exists.
    commentWrite.removed(extensionKey);
    textMarks = withoutAnnotator(textMarks, extensionKey);
  }

  function captureTextSelection(): void {
    const selection = window.getSelection();
    if (!selection || selection.isCollapsed || selection.rangeCount !== 1 || !messageBody) return;
    const selected = selection.getRangeAt(0);
    if (!selectionStartedHere && !messageBody.contains(selected.commonAncestorContainer)) return;

    const selectionStart = textOffset(messageBody, selected.startContainer, selected.startOffset, 0);
    const selectionEnd = textOffset(
      messageBody,
      selected.endContainer,
      selected.endOffset,
      parts.reduce((sum, part) => sum + part.plainText.length, 0),
    );
    const ranges = selectionRanges(parts, partOffsets, selectionStart, selectionEnd);
    selectedRanges = ranges;
    if (ranges.length > 0) selectedCommentTargets = [];
  }

  function trackTextSelection(node: HTMLElement): { destroy: () => void } {
    const clearBeforePointerSelection = (event: PointerEvent) => {
      if (
        event.target instanceof Node &&
        selectionActionsElement?.contains(event.target)
      ) return;
      selectionStartedHere = event.target instanceof Node && node.contains(event.target);
      selectedRanges = [];
    };
    const finishPointerSelection = () => {
      captureTextSelection();
      selectionStartedHere = false;
    };
    const captureKeyboardSelection = () => {
      const selection = window.getSelection();
      if (selection?.isCollapsed && !selectionActionsElement?.contains(document.activeElement)) {
        selectedRanges = [];
        return;
      }
      captureTextSelection();
    };
    document.addEventListener("pointerdown", clearBeforePointerSelection);
    document.addEventListener("pointerup", finishPointerSelection);
    document.addEventListener("selectionchange", captureTextSelection);
    document.addEventListener("keyup", captureKeyboardSelection);
    node.addEventListener("click", handleMarkedClick);
    node.addEventListener("keydown", handleMarkedKeydown);
    return {
      destroy: () => {
        document.removeEventListener("pointerdown", clearBeforePointerSelection);
        document.removeEventListener("pointerup", finishPointerSelection);
        document.removeEventListener("selectionchange", captureTextSelection);
        document.removeEventListener("keyup", captureKeyboardSelection);
        node.removeEventListener("click", handleMarkedClick);
        node.removeEventListener("keydown", handleMarkedKeydown);
      },
    };
  }

  function applyTextSelection(extensionKey: string, targetMarked: boolean): void {
    if (selectedRanges.length === 0) return;
    extensionSlot?.sendExtensionEvent(
      extensionKey,
      textSelectionEvent(selectedRanges, targetMarked),
    );
    selectedRanges = [];
    window.getSelection()?.removeAllRanges();
  }

  function activateMarkedText(target: EventTarget | null): void {
    const segment = markedSegment(target);
    if (!segment) return;
    const targets = commentTargetsForSegment(annotators, parts, segment.part, segment.start, segment.end);
    if (targets.length === 0) return;
    selectedRanges = [];
    window.getSelection()?.removeAllRanges();
    commentReturnFocus = segment.mark;
    if (targets.length === 1) {
      openCommentEditor(targets[0]);
    } else {
      selectedCommentTargets = targets;
    }
  }

  function handleMarkedClick(event: MouseEvent): void {
    activateMarkedText(event.target);
  }

  function handleMarkedKeydown(event: KeyboardEvent): void {
    if (event.key !== "Enter" && event.key !== " ") return;
    if (!(event.target instanceof HTMLElement) || !event.target.matches("mark[data-chat-text-actions]")) return;
    event.preventDefault();
    activateMarkedText(event.target);
  }

  function openCommentEditor(target: CommentTarget, returnFocus?: HTMLElement): void {
    commentWrite.clear();
    if (returnFocus) commentReturnFocus = returnFocus;
    selectedCommentTargets = [];
    selectedRanges = [];
    window.getSelection()?.removeAllRanges();
    commentEditor = commentEditorFor(target);
    void tick().then(() => commentInputElement?.focus());
  }

  function closeCommentEditor(): void {
    commentWrite.clear();
    const closedRange = commentEditor?.ranges[0];
    commentEditor = null;
    selectedCommentTargets = [];
    const focusTarget = commentReturnFocus;
    commentReturnFocus = null;
    void tick().then(() => {
      if (focusTarget?.isConnected) {
        focusTarget.focus();
        return;
      }
      if (!closedRange || !messageBody) return;
      markCovering(messageBody, closedRange)?.focus();
    });
  }

  function failPendingComment(reason: string): void {
    if (!commentEditor?.operationId) return;
    commentEditor = failComment(commentEditor, reason);
    void tick().then(() => commentInputElement?.focus());
  }

  /// Hand one comment write to the extension frame and guarantee the editor
  /// leaves its pending state, whether the frame answers, is already gone, or
  /// stays silent.
  function beginCommentOperation(write: CommentWrite | null): void {
    if (!commentEditor || !write) return;
    const { extensionKey, appName } = commentEditor;
    commentWrite.begin(extensionKey, write.operationId, appName,
      () => extensionSlot?.sendExtensionEvent(extensionKey, write.event) ?? false);
  }

  function saveComment(): void {
    if (!commentEditor) return;
    const { editor, write } = commentSaveRequest(commentEditor, () => crypto.randomUUID());
    commentEditor = editor;
    beginCommentOperation(write);
  }

  function deleteComment(): void {
    if (!commentEditor) return;
    const { editor, write } = commentDeleteRequest(commentEditor, () => crypto.randomUUID());
    commentEditor = editor;
    beginCommentOperation(write);
  }

  // Escape always closes. Cancelling a pending write only abandons this
  // editor's interest in the reply — a late reply is ignored because the
  // matching editor is gone — and it must never be possible to trap the user
  // in a dialog waiting on an app that may never answer.
  function handleCommentEditorKeydown(event: KeyboardEvent): void {
    if (event.key === "Escape") closeCommentEditor();
  }

  onDestroy(commentWrite.clear);

  const roleLabel = $derived(
    message.role === "user"
      ? "You"
      : message.role === "assistant"
        ? (authorName ?? "Assistant")
        : message.role === "tool-status"
          ? "Tool"
          : "System",
  );
  const statusLabel = $derived(
    message.status === "failed"
      ? "Failed"
      : message.status === "cancelled"
        ? "Cancelled"
      : message.status === "interrupted"
        ? "Interrupted"
        : message.status === "pending"
          ? "Running"
          : message.role === "tool-status"
            ? "Tool used"
            : null,
  );

  const remedy = $derived(
    message.role === "assistant" && message.status === "failed" && message.run_id
      ? chatRemedy($records, message.run_id)
      : null,
  );

  function openRun() {
    currentTab.set("system");
  }
</script>

<article class="entry {message.role} {message.status ?? ''}">
  {#if message.role === "assistant"}
    <div class="avatar" aria-hidden="true">
      {#if message.status === "pending"}
        <LoadingIndicator size={1.9} markSize={1.2} inheritColor />
      {:else}
        <KestralMark size="1.2rem" />
      {/if}
    </div>
  {/if}

  <div class="content">
    {#if message.role !== "user"}
      <span class="author">{roleLabel}</span>
    {/if}

    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <div class="bubble" onclick={(event) => void copyCode(event)} oncopy={copySelection}>
      {#if message.status === "pending" && message.role !== "user" && !message.text && !message.reasoning}
        <div class="status status-pending" role="status" aria-live="polite">Thinking</div>
      {:else if message.status === "failed" || message.status === "interrupted" || message.status === "cancelled"}
        <div class="status status-{message.status}" role="status" aria-live="polite">
          {statusLabel}
        </div>
      {:else if message.role === "tool-status" && statusLabel}
        <div class="status status-completed" role="status" aria-live="polite">{statusLabel}</div>
      {/if}
      {#if message.role === "assistant"}
        {#if message.status === "completed" && message.text.trim() !== "" && message.created_at}
          <ChatExtensionSlot
            bind:this={presentationSlot}
            pointName="message-presentation"
            single
            context={{
              thread_id: threadId,
              resource_id: threadResourceId,
              message_id: message.id,
              assistant_message_number: assistantMessageNumber,
              assistant_response_excerpt: message.text.slice(0, 500),
              assistant_response_text: message.text,
              created_at: message.created_at,
              completed_at: message.completed_at ?? message.created_at,
              role: "assistant",
              part_count: parts.length,
              parts: parts.map((part) => ({
                index: part.index,
                excerpt: part.excerpt,
                plain_text: part.plainText,
              })),
            }}
            onExtensionState={handlePresentationState}
            onExtensionRemoved={handlePresentationRemoved}
            onExtensionStatus={handlePresentationStatus}
          />
        {/if}
        {#if !presentationActive || originalVisible}
        <!-- Assistant replies are Markdown; renderMarkdown escapes first, so
             this {@html} only ever contains tags the renderer itself emits. -->
        {#if message.status !== "pending" && message.text.trim() === ""}
          <p class="empty-reply" role="status">
            {#if message.reasoning && !showThinking}
              No visible reply was produced. Enable “Show provider thinking” in Chat settings to inspect the model’s thinking.
            {:else if message.reasoning}
              No visible reply was produced before the model stopped.
            {:else}
              No visible reply was produced.
            {/if}
          </p>
        {:else if annotators.length > 0 && parts.length > 0}
          <div class="text markdown" bind:this={messageBody} use:trackTextSelection>
            {@html withSources(
              renderMarkdownWithMarks(message.text, renderedMarkRanges(annotators, parts, partOffsets)),
            )}
          </div>
        {:else}
          <div class="text markdown">{@html withSources(renderMarkdown(message.text))}</div>
        {/if}
        {#if documents.length}
          <details class="search-sources">
            <summary>Document excerpts ({documents.length})</summary>
            {#each documents as source}
              <p>
                <strong><bdi>{source.path || source.resource_id}</bdi></strong> · <bdi>{source.location}</bdi>
                <br /><bdi>{source.excerpt}</bdi>
                <br /><small>{source.provider} · {source.resource_id} · {source.method} · offset {source.offset}
                  <br />SHA-256: {source.sha256}</small>
              </p>
            {/each}
          </details>
        {/if}
        {#if sources?.length || unread.length}
          <RetrievedSources sources={sources ?? []} {unread} />
        {/if}
        {/if}
        {#if presentationActive}
          <button
            type="button"
            class="source-toggle"
            aria-expanded={originalVisible}
            onclick={toggleOriginal}
          >
            {originalVisible ? "Hide original" : "Show original"}
          </button>
        {/if}
      {:else}
        {#if message.imported?.attachments.length}
          <p class="left-behind">Not imported: {message.imported.attachments.join(", ")}</p>
        {/if}
        {#if message.attachments?.length}
          <div class="attachments">
            {#each imagesOf(message.attachments) as image (image.sha256)}
              <AttachedImage {threadId} {image} />
            {/each}
            {#each documentsOf(message.attachments) as document (document.document_id)}
              <AttachedDocument {document} />
            {/each}
            {#each filesOf(message.attachments) as file (file.sha256)}
              <AttachedFile {file} />
            {/each}
          </div>
        {/if}
        {#if message.text}<p class="text">{message.text}</p>{/if}
      {/if}

      {#if selectionActions.length > 0 || selectionCommentActions.length > 0}
        <div
          class="viewport-actions"
          bind:this={selectionActionsElement}
          aria-label="Selected text actions"
        >
          {#each selectionActions as action (action.extensionKey)}
            <button
              type="button"
              class="selection-action"
              onpointerdown={(event) => event.preventDefault()}
              onclick={() => applyTextSelection(action.extensionKey, action.targetMarked)}
            >
              {action.label}{action.deletesComments ? " and delete attached comment" : ""}
              {#if selectionActions.length > 1}<span> with {action.appName}</span>{/if}
            </button>
          {/each}
          {#each selectionCommentActions as action (action.extensionKey)}
            <button
              type="button"
              class="selection-action secondary"
              onpointerdown={(event) => event.preventDefault()}
              onclick={(event) => openCommentEditor(action, event.currentTarget)}
            >
              {action.label}{#if selectionCommentActions.length > 1}<span> with {action.appName}</span>{/if}
            </button>
          {/each}
          <span class="selection-copy-hint">Copy still works normally.</span>
        </div>
      {/if}

      {#if selectedCommentTargets.length > 0}
        <div class="viewport-actions" aria-label="Marked text actions">
          {#each selectedCommentTargets as target (target.extensionKey)}
            <button
              type="button"
              class="selection-action"
              onclick={(event) => openCommentEditor(target, event.currentTarget)}
            >
              {target.label}{#if selectedCommentTargets.length > 1}<span> with {target.appName}</span>{/if}
            </button>
          {/each}
          <button type="button" class="tray-cancel" onclick={() => selectedCommentTargets = []}>Cancel</button>
        </div>
      {/if}

      {#if commentEditor}
        <dialog
          open
          class="comment-editor"
          aria-label={commentEditor.comment ? "Edit reading comment" : "Add reading comment"}
          onkeydown={handleCommentEditorKeydown}
        >
          <label>
            <span>Comment</span>
            <textarea
              bind:this={commentInputElement}
              bind:value={commentEditor.value}
              maxlength={MAX_TEXT_COMMENT_CHARACTERS}
              rows="3"
              disabled={commentEditor.operationId !== null}
            ></textarea>
          </label>
          <div class="comment-editor-actions">
            <button type="button" class="selection-action" disabled={commentEditor.operationId !== null} onclick={saveComment}>
              {commentEditor.operationId ? "Saving…" : "Save comment"}
            </button>
            {#if commentEditor.comment}
              <button type="button" class="delete-comment" disabled={commentEditor.operationId !== null} onclick={deleteComment}>
                {commentEditor.confirmDelete ? "Confirm delete" : "Delete comment"}
              </button>
            {/if}
            <button type="button" class="tray-cancel" onclick={closeCommentEditor}>Cancel</button>
          </div>
          {#if commentEditor.error}
            <p class="comment-error" role="alert">{commentEditor.error}</p>
          {/if}
        </dialog>
      {/if}

      {#if incompleteNote}
        <p class="incomplete-note">{incompleteNote}</p>
      {/if}

      {#if message.role === "user" && message.status === "interrupted"}
        <p class="interrupted-note">
          Kestral stopped before a reply was saved. This was not sent again, because it may already
          have had effects.
        </p>
        {#if onSendAgain}
          <button type="button" class="send-again" onclick={onSendAgain}>
            Send again
          </button>
        {/if}
      {/if}
      {#if showThinking && message.role === "assistant" && message.reasoning}
        <details class="reasoning">
          <summary>Thinking</summary>
          <div class="reasoning-text">{message.reasoning}</div>
        </details>
      {/if}

      <!-- Extensions act on the response text, so mount them only once the
           response is complete — a pending message would hand them a partial
           or empty text. A message without a host timestamp cannot satisfy the
           v5 context, so it gets no extension rather than a fabricated time. -->
      {#if message.role === "assistant" && message.status !== "pending" && message.text.trim() !== "" && message.created_at}
        <ChatExtensionSlot
          bind:this={extensionSlot}
          pointName="message-actions"
          context={{
            thread_id: threadId,
            resource_id: threadResourceId,
            message_id: message.id,
            assistant_message_number: assistantMessageNumber,
            assistant_response_excerpt: message.text.slice(0, 500),
            assistant_response_text: message.text,
            created_at: message.created_at,
            // Assistant responses have always been persisted only after their
            // text was complete, so a message stored before `completed_at`
            // existed still reports its true full-response time here.
            completed_at: message.completed_at ?? message.created_at,
            role: "assistant",
            part_count: parts.length,
            parts: parts.map((part) => ({
              index: part.index,
              excerpt: part.excerpt,
              plain_text: part.plainText,
            })),
          }}
          onExtensionState={handleExtensionState}
          onExtensionRemoved={handleExtensionRemoved}
        />
      {/if}

      {#each created as files (files.artifactId)}
        <CreatedFiles created={files} openArtifact={() => openArtifact(files.artifactId)} attach={onAttach} />
      {/each}
      {#each artifactCards as artifact (artifact.id)}
        <ArtifactInlineCard {artifact} openArtifacts={() => openArtifact(artifact.id)} />
      {/each}

      {#each permissionProposals as proposal (proposal.artifactId)}
        <PermissionProposalCard {proposal} />
      {/each}

      {#if remedy === "providers"}
        <button type="button" class="artifact-link" onclick={() => openAppSettings("llm-provider", "LLM Provider")}>
          Open Model providers
        </button>
      {:else if remedy === "usage"}
        <button type="button" class="artifact-link" onclick={openUsage}>Open Usage</button>
      {:else if remedy === "permissions"}
        <button type="button" class="artifact-link" onclick={() => openAppPermissions(permissionHolder)}>Open Permissions</button>
      {:else if remedy === "engine" && onRetryPlain}
        <button type="button" class="artifact-link" onclick={onRetryPlain}>Retry with Plain LLM</button>
      {/if}
      {#if !showMetadata && message.status === "failed" && message.run_id && runAvailable}
        {@const runId = message.run_id}
        <button type="button" class="artifact-link" onclick={() => openActivity(runId)}>View activity in System</button>
      {/if}

      {#if copyable || onRetry || onEdit || onContinue || onReadAloud || onPin}
        <div class="message-actions">
          {#if onRetry}
            <button type="button" title="Sends your message again. Actions the earlier attempt already ran are not undone." onclick={onRetry}>Retry</button>
          {/if}
          {#if onEdit}
            <button type="button" title="Puts your message back in the message box" onclick={onEdit}>Edit</button>
          {/if}
          {#if onContinue}
            <button type="button" onclick={onContinue}>Continue</button>
          {/if}
          {#if copyable}
            <button type="button" aria-label="Copy message" onclick={() => void copyMessage()}>
              {copyState === "copied" ? "Copied" : copyState === "failed" ? "Copy failed" : "Copy"}
            </button>
          {/if}
          {#if onReadAloud}
            <button type="button" onclick={onReadAloud}>{beingRead ? "Stop reading" : "Read aloud"}</button>
          {/if}
          {#if onPin}
            <button type="button" title="A pinned message goes to the model even when the chat is too long for it" aria-pressed={pinned} onclick={onPin}>{pinned ? "Pinned" : "Pin"}</button>
          {/if}
        </div>
      {/if}

      {#if showMetadata && message.run_id}
        {#if runAvailable === true}
          <details class="run-details">
            <summary>Details</summary>
            <div class="run-meta">
              <code>{message.run_id}</code>
              <button type="button" class="artifact-link" onclick={openRun}>View activity in System</button>
            </div>
          </details>
        {/if}
      {/if}
    </div>
  </div>
</article>

<style>
  .attachments {
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem;
  }
  .left-behind {
    margin: 0 0 0.4rem;
    font-size: 0.82rem;
    color: var(--color-text-muted);
    overflow-wrap: anywhere;
  }
  .attachments + .text {
    margin-top: 0.6rem;
  }
  .search-sources {
    overflow-wrap: anywhere;
    margin-block: 0.75rem;
  }
  .search-sources summary {
    cursor: pointer;
    min-height: 1.5rem;
  }
  .entry {
    display: flex;
    gap: 0.85rem;
    align-items: flex-start;
  }
  .entry.user {
    flex-direction: row-reverse;
  }
  .entry.tool-status {
    opacity: 1;
  }
  .entry.pending .bubble {
    opacity: 0.7;
  }
  .avatar {
    flex-shrink: 0;
    width: 1.9rem;
    height: 1.9rem;
    border-radius: 50%;
    display: grid;
    place-items: center;
    background: var(--color-text);
    color: var(--color-accent-contrast);
    margin-top: 0.1rem;
  }
  .content {
    min-width: 0;
    max-width: min(44rem, 90%);
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
  }
  .entry.user .content {
    align-items: flex-end;
  }
  .author {
    font-size: 0.78rem;
    font-weight: 600;
    color: var(--color-text);
  }
  .bubble {
    display: grid;
    /* Not `auto`: code and tables must scroll inside the bubble instead. */
    grid-template-columns: minmax(0, 1fr);
    gap: 0.7rem;
    word-break: break-word;
  }
  .entry.user .bubble {
    background: var(--color-surface-muted);
    border-radius: 18px 18px 4px 18px;
    padding: 0.75rem 0.95rem;
  }
  .entry.assistant .bubble {
    background: transparent;
  }
  .entry.tool-status .bubble,
  .entry.system .bubble {
    background: var(--color-surface-muted);
    border: 1px solid var(--color-border);
    border-radius: 12px;
    padding: 0.7rem 0.9rem;
    font-size: 0.88rem;
    color: var(--color-text-muted);
  }
  .empty-reply {
    margin: 0;
    color: var(--color-text-muted);
    font-size: 0.9rem;
    font-style: italic;
    line-height: 1.5;
  }
  .entry.failed .bubble,
  .entry.refused .bubble,
  .entry.cancelled .bubble {
    background: var(--color-warning-soft);
    border: 1px solid var(--color-warning-border);
    border-radius: 12px;
    padding: 0.75rem 0.95rem;
  }
  .text {
    margin: 0;
    white-space: pre-line;
    line-height: 1.6;
    color: var(--color-text);
    font-size: 0.95rem;
  }
  .entry.user .text {
    color: var(--color-text);
  }
  /* Rendered Markdown for assistant replies. Tight, readable spacing that
     matches the conversation rhythm rather than document defaults. */
  .markdown {
    line-height: 1.6;
    color: var(--color-text);
    font-size: 0.95rem;
  }
  .markdown :global(p) {
    margin: 0 0 0.7rem;
  }
  .markdown :global(p:last-child) {
    margin-bottom: 0;
  }
  .markdown :global(h1),
  .markdown :global(h2),
  .markdown :global(h3),
  .markdown :global(h4),
  .markdown :global(h5),
  .markdown :global(h6) {
    margin: 0.9rem 0 0.5rem;
    line-height: 1.3;
    font-weight: 600;
  }
  .markdown :global(h1) { font-size: 1.25rem; }
  .markdown :global(h2) { font-size: 1.15rem; }
  .markdown :global(h3) { font-size: 1.05rem; }
  .markdown :global(h4),
  .markdown :global(h5),
  .markdown :global(h6) { font-size: 0.98rem; }
  .markdown :global(ul),
  .markdown :global(ol) {
    margin: 0 0 0.7rem;
    padding-left: 1.4rem;
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
  }
  .markdown :global(.citation) {
    font-size: 0;
  }
  .markdown :global(.citation::before) {
    content: attr(data-label);
    font-size: 0.85rem;
  }
  .markdown :global(.citation.unmatched::before) {
    color: var(--color-warning-text);
  }
  .markdown :global(a) {
    color: var(--color-accent);
    text-decoration: underline;
  }
  .markdown :global(strong) {
    font-weight: 600;
  }
  .markdown :global(code) {
    font-family: Consolas, "SF Mono", monospace;
    font-size: 0.85em;
    background: var(--color-surface-muted);
    padding: 0.1rem 0.35rem;
    border-radius: 6px;
    overflow-wrap: anywhere;
  }
  /* Until it is drawn, and if it cannot be, a formula shows its source. */
  .markdown :global(chat-formula) {
    font-family: Consolas, "SF Mono", monospace;
    font-size: 0.9em;
    overflow-wrap: anywhere;
  }
  .markdown :global(chat-formula[data-display]) {
    display: block;
    margin: 0 0 0.7rem;
    white-space: pre-wrap;
  }
  .markdown :global(chat-formula:has(mark)) {
    background: var(--color-success-soft);
  }
  .markdown :global(pre) {
    position: relative;
    margin: 0 0 0.7rem;
    /* The copy button has a row of its own, or it would hide the end of the first line. */
    padding: 2.1rem 0.9rem 0.8rem;
    background: var(--color-surface-muted);
    border: 1px solid var(--color-border);
    border-radius: 10px;
    overflow-x: auto;
  }
  .markdown :global(pre code) {
    background: transparent;
    padding: 0;
    font-size: 0.82rem;
    line-height: 1.5;
    white-space: pre;
  }
  /* Tables scroll locally when their content is wider than the message. */
  .markdown :global(.markdown-table) {
    max-width: 100%;
    margin: 0 0 0.7rem;
    overflow-x: auto;
  }
  .markdown :global(table) {
    width: max-content;
    min-width: 100%;
    border-collapse: collapse;
  }
  .markdown :global(th),
  .markdown :global(td) {
    padding: 0.45rem 0.6rem;
    border: 1px solid var(--color-border-subtle);
    text-align: left;
    vertical-align: top;
    word-break: normal;
  }
  .markdown :global(th) {
    background: var(--color-surface-muted);
    font-weight: 600;
  }
  .markdown :global(.align-center) { text-align: center; }
  .markdown :global(.align-right) { text-align: right; }
  .markdown :global(blockquote) {
    margin: 0 0 0.7rem;
    padding: 0.2rem 0 0.2rem 0.9rem;
    border-left: 3px solid var(--color-border-strong);
    color: var(--color-text-soft);
  }
  .markdown :global(hr) {
    border: none;
    border-top: 1px solid var(--color-border-subtle);
    margin: 0.9rem 0;
  }
  .markdown :global(mark[data-chat-text-mark]) {
    color: inherit;
    background: var(--color-success-soft);
    border-bottom: 2px solid var(--color-success-text);
    padding-block: 0.05em;
  }
  .markdown :global(mark[data-chat-text-comment]) {
    background: var(--color-comment-soft);
    border-bottom: 2px dotted var(--color-comment-border);
    color: var(--color-comment-text);
  }
  .markdown :global(mark[data-chat-text-actions]) {
    cursor: pointer;
  }
  .markdown :global(mark[data-chat-text-actions]:focus-visible) {
    outline: 2px solid var(--color-focus-ring);
    outline-offset: 2px;
  }
  .viewport-actions,
  .comment-editor {
    position: fixed;
    z-index: 40;
    inset-inline-start: 50%;
    inset-block-end: 1rem;
    transform: translateX(-50%);
    width: max-content;
    max-width: calc(100vw - 2rem);
    max-height: calc(100vh - 2rem);
    max-height: calc(100dvh - 2rem);
    overflow: auto;
    border: 1px solid var(--color-border-strong);
    background: var(--color-surface);
  }
  .viewport-actions {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 0.4rem 0.65rem;
    justify-content: center;
    padding: 0.5rem 0.65rem;
    border-radius: 0.75rem;
  }
  .selection-action {
    min-height: 2rem;
    border: 1px solid var(--color-accent);
    border-radius: 999px;
    padding: 0.25em 0.7em;
    background: var(--color-accent);
    color: var(--color-accent-contrast);
    font: inherit;
    font-size: 0.8rem;
    font-weight: 600;
    cursor: pointer;
  }
  .selection-action.secondary {
    background: var(--color-surface);
    color: var(--color-accent);
  }
  .selection-action:focus-visible {
    outline: 2px solid var(--color-focus-ring);
    outline-offset: 2px;
  }
  .selection-copy-hint {
    color: var(--color-text-muted);
    font-size: 0.78rem;
  }
  .tray-cancel,
  .delete-comment {
    min-height: 2rem;
    border: 1px solid var(--color-border);
    border-radius: 999px;
    padding: 0.25em 0.7em;
    background: var(--color-surface);
    color: var(--color-text);
    font: inherit;
    font-size: 0.8rem;
    cursor: pointer;
  }
  .delete-comment {
    color: var(--color-danger-text);
    border-color: var(--color-danger-border);
  }
  .tray-cancel:focus-visible,
  .delete-comment:focus-visible,
  .comment-editor textarea:focus-visible {
    outline: 2px solid var(--color-focus-ring);
    outline-offset: 2px;
  }
  .comment-editor {
    width: min(28rem, calc(100vw - 2rem));
    display: grid;
    gap: 0.65rem;
    padding: 0.8rem;
    border-radius: 0.85rem;
    margin: 0;
    color: var(--color-text);
  }
  .comment-editor-actions {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 0.5rem 0.75rem;
  }
  .comment-editor label {
    display: grid;
    gap: 0.3rem;
    color: var(--color-text);
    font-size: 0.85rem;
    font-weight: 600;
  }
  .comment-editor textarea {
    width: 100%;
    max-height: 10rem;
    resize: vertical;
    border: 1px solid var(--color-border-strong);
    border-radius: 0.6rem;
    padding: 0.6rem;
    background: var(--color-surface);
    color: var(--color-text);
    font: inherit;
    font-weight: 400;
  }
  .comment-editor button:disabled {
    cursor: default;
    opacity: 0.6;
  }
  .comment-error {
    margin: 0;
    color: var(--color-danger-text);
    font-size: 0.82rem;
  }
  .status {
    width: fit-content;
    border-radius: 999px;
    padding: 0.2rem 0.55rem;
    font-size: 0.7rem;
    font-weight: 700;
    text-transform: uppercase;
    letter-spacing: 0.02em;
  }
  .status-failed {
    background: var(--color-warning-soft);
    color: var(--color-warning-text);
  }
  .status-refused {
    background: var(--color-warning-soft);
    color: var(--color-warning-text);
  }
  .status-interrupted {
    background: var(--color-warning-soft);
    color: var(--color-warning-text);
  }
  .incomplete-note,
  .interrupted-note {
    margin: 0.35rem 0;
    font-size: 0.85rem;
  }
  .send-again {
    align-self: flex-start;
    width: fit-content;
    border: 1px solid var(--color-border-strong);
    border-radius: 0.375rem;
    background: var(--color-surface);
    color: var(--color-text);
    padding: 0.3rem 0.7rem;
    font: inherit;
    font-size: 0.85rem;
  }
  .status-cancelled {
    background: var(--color-warning-soft);
    color: var(--color-warning-text);
  }
  .status-pending {
    background: var(--color-surface-muted);
    color: var(--color-text-muted);
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
  }
  .status-pending::before {
    content: "";
    width: 0.4rem;
    height: 0.4rem;
    border-radius: 50%;
    background: var(--color-text-muted);
    animation: pulse 1.1s infinite ease-in-out;
  }
  .status-completed {
    background: var(--color-success-soft);
    color: var(--color-success-text);
  }
  @keyframes pulse {
    0%, 100% { opacity: 0.3; }
    50% { opacity: 1; }
  }
  .artifact-link {
    width: fit-content;
    /* 24 CSS px minimum touch target (WCAG 2.2 SC 2.5.8); centering the text
       in a taller flex box keeps the link's position visually unchanged. */
    min-height: 1.5rem;
    display: inline-flex;
    align-items: center;
    border: none;
    background: transparent;
    color: var(--color-accent);
    padding: 0;
    font-size: 0.82rem;
    font-weight: 500;
    cursor: pointer;
  }
  .artifact-link:hover {
    text-decoration: underline;
  }
  .warning {
    margin: 0;
    color: var(--color-warning-text);
    background: var(--color-warning-soft);
    border: 1px solid var(--color-warning-border);
    border-radius: 10px;
    padding: 0.7rem 0.85rem;
    font-size: 0.85rem;
    line-height: 1.45;
  }
  .run-details {
    font-size: 0.82rem;
    color: var(--color-text-faint);
  }
  .reasoning {
    max-width: 65ch;
    color: var(--color-text-muted);
    font-size: 0.86rem;
  }
  .reasoning summary {
    width: fit-content;
    cursor: pointer;
    font-weight: 600;
  }
  .reasoning-text {
    margin-top: 0.5rem;
    padding: 0.65rem 0.75rem;
    border-left: 2px solid var(--color-border-strong);
    white-space: pre-wrap;
    line-height: 1.55;
  }
  .run-details summary {
    cursor: pointer;
    color: var(--color-text-soft);
  }
  .run-meta {
    margin-top: 0.5rem;
    display: flex;
    gap: 0.8rem;
    align-items: center;
    flex-wrap: wrap;
  }
  code {
    font-family: Consolas, "SF Mono", monospace;
    font-size: 0.78rem;
    color: var(--color-text-soft);
    background: var(--color-surface-muted);
    padding: 0.2rem 0.4rem;
    border-radius: 6px;
    overflow-wrap: anywhere;
  }
  .entry.user code {
    background: var(--color-surface-hover);
  }
  .source-toggle {
    display: inline-block;
    margin-top: 0.4rem;
    padding: 0;
    border: 0;
    background: transparent;
    color: var(--color-text-muted);
    font: inherit;
    font-size: 0.78rem;
    text-decoration: underline;
    cursor: pointer;
  }
  .source-toggle:focus-visible {
    outline: 2px solid var(--color-focus-ring);
    outline-offset: 3px;
  }
  .message-actions {
    display: flex;
    flex-wrap: wrap;
    gap: 0.35rem;
    margin-top: 0.35rem;
  }
  .message-actions button {
    min-height: 1.5rem;
    border: 1px solid var(--color-border-subtle);
    border-radius: 6px;
    padding: 0.15rem 0.55rem;
    background: transparent;
    color: var(--color-text-muted);
    font-size: 0.75rem;
  }
  .markdown :global(.copy-code) {
    position: absolute;
    top: 0.3rem;
    right: 0.3rem;
    min-height: 1.5rem;
    border: 1px solid var(--color-border-strong);
    border-radius: 6px;
    padding: 0.1rem 0.5rem;
    background: var(--color-surface-raised);
    color: var(--color-text);
    font-size: 0.75rem;
  }
  .markdown :global(.copy-code::after) {
    content: "Copy";
  }
  .markdown :global(.copy-code[data-state="copied"]::after) {
    content: "Copied";
  }
  .markdown :global(.copy-code[data-state="failed"]::after) {
    content: "Copy failed";
  }
</style>
