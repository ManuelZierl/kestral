<script lang="ts">
  import { approvalsAnswered, routineReview } from "$lib/stores/routineReview";
  import { onMount, tick, untrack } from "svelte";
  import { get } from "svelte/store";
  import { isRemoteTransport, listenHostEvent, openExternalUrl } from "$lib/hostTransport";
  import {
    dismissTimedOutRequest,
    listTimedOutRequests,
    cancelLlmOAuth,
    type LlmOAuthEvent,
    type TrustedNoticeRecord,
    resolveApproval,
    resolveInstallApproval,
    resolveLlmOAuthPrompt,
    type ApprovalFacts,
    type ApprovalResolution,
    listArtifacts,
    listIdentities,
    listInstalledApps,
    listTrustedFileResources,
    getApprovalInput,
    type ChromeRequest,
  } from "$lib/api";
  import {
    approveLabel,
    capabilityEffectSummary,
    dataScopeIsBroad,
    dataScopeSummary,
    conditionSummary,
    denyLabel,
    durationSummary,
    scopeSummary,
  } from "$lib/chrome/approvalLanguage";
  import {
    forgetStartedOAuthSession,
    recordOAuthSessionResult,
    setPendingChromeRequests,
    startedOAuthSessions,
    oauthSessionResults,
  } from "$lib/stores/chromeState";
  import { appendTrustedNotice } from "$lib/stores/trustedNotices";
  import { openAppPermissions, openActivity, openPermission } from "$lib/stores/navigation";
  import {
    applyOAuthEvent,
    registerOAuthSession,
    type OAuthSessionState,
  } from "$lib/chrome/oauthChromeState";
  import {
    listRoutineApprovals,
    resolveRoutineApproval,
    type PendingRoutineApproval,
  } from "$lib/routinesApi";
  import {
    appSubject,
    EMPTY_DIRECTORY,
    firstSentence,
    hostActionTitle,
    mentionedSubjects,
    resourceRows,
    scopeText,
    type ApprovalDirectory,
  } from "$lib/chrome/approvalSubjects";
  import { artifacts } from "$lib/stores/artifacts";
  import { identities } from "$lib/stores/identities";
  import { apps } from "$lib/stores/apps";
  import { grantUseLabel, holderLabel } from "$lib/system/actionLabel";
  import ExactInput from "$lib/chrome/ExactInput.svelte";
  import InputFacts from "$lib/chrome/InputFacts.svelte";
  import StoredEntries from "$lib/chrome/StoredEntries.svelte";
  import { humanName } from "$lib/apps/humanName";

  interface Props {
    onReady: () => void;
  }

  type HostDownloadEvent =
    | { kind: "requested"; file_name: string; directory: string }
    | { kind: "finished"; file_name: string; directory: string; success: boolean }
    | { kind: "failed"; file_name: string; error: string };

  interface DownloadNotice {
    id: number;
    fileName: string;
    message: string;
    status: "pending" | "success" | "failure";
  }

  let { onReady }: Props = $props();

  let queue = $state<ChromeRequest[]>([]);
  let notices = $state<TrustedNoticeRecord[]>([]);
  let timedOut = $state<ChromeRequest[]>([]);
  let settledNotices = $state<{ id: number; message: string }[]>([]);
  let nextSettledNoticeId = 0;
  // Set briefly after the host swaps the dialog by itself, so that a click
  // meant for the old request cannot answer the next one.
  let settling = $state(false);
  let decidingId: number | null = null;
  let now = $state(Date.now());
  let downloadNotices = $state<DownloadNotice[]>([]);
  let nextDownloadNoticeId = 0;
  let deciding = $state(false);
  let decisionError = $state<string | null>(null);
  let oauthQueue = $state<OAuthSessionState[]>([]);
  let oauthValue = $state("");
  let oauthBusy = $state(false);
  let oauthError = $state<string | null>(null);
  let activeInteraction = $state<"approval" | "oauth" | null>(null);
  let routineApprovals = $state<PendingRoutineApproval[]>([]);
  let routineApprovalBusy = $state(false);
  let routineApprovalError = $state<string | null>(null);
  let routinePoller: ReturnType<typeof setInterval> | null = null;
  let deferred = $state(false);
  // A background routine never interrupts: its dialog opens only on request.
  let reviewingRoutines = $state(false);
  let dialog = $state<HTMLElement | null>(null);
  let denyButton = $state<HTMLButtonElement | null>(null);
  let oauthCancelButton = $state<HTMLButtonElement | null>(null);
  let oauthPrompt = $state<HTMLFormElement | null>(null);

  // Per-grant checkbox state for a batched install checklist, one boolean per
  // grant in the current install prompt. Reset whenever the prompt changes.
  let installSelections = $state<boolean[]>([]);

  const current = $derived(activeInteraction === "approval" ? queue[0] : undefined);
  const currentOAuth = $derived(activeInteraction === "oauth" ? oauthQueue[0] : undefined);
  const currentRoutineApproval = $derived(
    reviewingRoutines && !deferred && activeInteraction === null && !current && !currentOAuth
      ? routineApprovals[0]
      : undefined,
  );
  const nextRoutineExpiry = $derived(
    routineApprovals.map((item) => item.expires_at).sort((a, b) => Date.parse(a) - Date.parse(b))[0],
  );
  // The host's records, used to name what a request is about.
  let directory = $state<ApprovalDirectory>({ ...EMPTY_DIRECTORY, incomplete: true });
  const installedName = (appId: string) => directory.apps.find((app) => app.id === appId)?.display_name;
  const DIRECTORY_RETRY_MS = 1000;

  /** Reads the lists again. One that cannot be read just now keeps what is already known. */
  async function loadDirectory(known: ApprovalDirectory): Promise<boolean> {
    let failed = false;
    async function read<T>(load: () => Promise<T[]>, previous: T[]): Promise<T[]> {
      try {
        return (await load()) ?? previous;
      } catch {
        failed = true;
        return previous;
      }
    }
    const [appList, artifactList, resources, identityList] = await Promise.all([
      read(() => listInstalledApps(), known.apps),
      read(() => listArtifacts(), known.artifacts.length > 0 ? known.artifacts : get(artifacts)),
      read(() => listTrustedFileResources(), known.resources),
      read(() => listIdentities(), known.identities.length > 0 ? known.identities : get(identities)),
    ]);
    directory = {
      apps: appList,
      artifacts: artifactList,
      resources,
      identities: identityList,
      // Lists read for an earlier request stay good enough to name things.
      incomplete: failed && (known.incomplete ?? false),
    };
    return !failed;
  }

  // Read ahead, so that a request opens with names instead of ids.
  const installedApps = $derived($apps.map((app) => app.manifest.app_id).join(" "));
  $effect(() => {
    if (installedApps) void loadDirectory(untrack(() => directory));
  });

  const subjectKey = $derived(current?.request_id ?? currentRoutineApproval?.run_id);
  $effect(() => {
    if (subjectKey === undefined) return;
    let retry: ReturnType<typeof setTimeout> | undefined;
    let closed = false;
    const load = async () => {
      if (!(await loadDirectory(untrack(() => directory))) && !closed) {
        retry = setTimeout(() => void load(), DIRECTORY_RETRY_MS);
      }
    };
    void load();
    return () => {
      closed = true;
      clearTimeout(retry);
    };
  });

  const scope = $derived(
    current?.kind === "grant-issuance" ? scopeSummary(current.prompt.scope) : null,
  );
  const dataScope = $derived(
    current?.kind === "grant-issuance" ? dataScopeSummary(current.prompt.data_scope) : null,
  );

  async function loadTimedOut() {
    try {
      timedOut = (await listTimedOutRequests()) ?? [];
    } catch {
      // The notice is a reminder; the request itself was already denied.
    }
  }

  async function dismissTimedOut(requestId: number) {
    timedOut = timedOut.filter((request) => request.request_id !== requestId);
    await dismissTimedOutRequest(requestId).catch(() => {});
  }

  function reviewTimedOut(request: ChromeRequest) {
    openAppPermissions(request.prompt.app_id);
    void dismissTimedOut(request.request_id);
  }

  const SETTLE_MS = 700;
  const DEVICE_CODE = "device_code";

  function optionLabel(label: string): string {
    return isRemoteTransport() ? label.replace(/ \(default\)$/, "") : label;
  }
  const APPROVAL_SECONDS = 300;

  function isSummarised(facts: ApprovalFacts | undefined): boolean {
    return Boolean(facts?.file_write || facts?.file_read || facts?.model_request || facts?.binary?.length);
  }

  /** `limit` keeps a wrong clock in this browser from promising more time than there is. */
  function timeLeft(expiresAt: string, limit = Infinity): string {
    const seconds = Math.ceil((Date.parse(expiresAt) - now) / 1000);
    if (!Number.isFinite(seconds)) return "a few minutes";
    const left = Math.min(limit, Math.max(0, seconds));
    if (left >= 2 * 86_400) return `${Math.floor(left / 86_400)} days`;
    if (left >= 2 * 3600) return `${Math.floor(left / 3600)} hours`;
    if (left >= 3600) return `${Math.floor(left / 60)} minutes`;
    return `${Math.floor(left / 60)}:${String(left % 60).padStart(2, "0")}`;
  }

  function advance() {
    activeInteraction = queue.length > 0 ? "approval" : oauthQueue.length > 0 ? "oauth" : null;
  }

  function explainSettled(message: string) {
    const id = ++nextSettledNoticeId;
    settledNotices = [...settledNotices, { id, message }].slice(-3);
    setTimeout(() => {
      settledNotices = settledNotices.filter((notice) => notice.id !== id);
    }, 10_000);
  }

  function holdAnswers() {
    settling = true;
    setTimeout(() => (settling = false), SETTLE_MS);
  }

  function settledMessage(resolution: ApprovalResolution | "answered-allow" | "answered-deny"): string {
    switch (resolution) {
      case "already-allowed":
      case "answered-allow":
        return "Already allowed in another window.";
      case "already-refused":
      case "answered-deny":
        return "Already refused in another window.";
      default:
        return "That request had already expired and was denied.";
    }
  }

  function closeSettled(requestId: number, resolution: ApprovalResolution | "answered-allow" | "answered-deny") {
    const index = queue.findIndex((request) => request.request_id === requestId);
    if (index < 0) return;
    queue = queue.filter((request) => request.request_id !== requestId);
    explainSettled(settledMessage(resolution));
    if (index === 0) holdAnswers();
    advance();
  }

  // Where the keyboard was before a dialog opened, to hand it back afterwards.
  let focusBefore: HTMLElement | null = null;
  const dialogOpen = $derived(Boolean(current || currentOAuth || currentRoutineApproval));
  $effect.pre(() => {
    if (dialogOpen) {
      const active = document.activeElement;
      if (active instanceof HTMLElement && active !== document.body && !active.closest(".chrome-backdrop")) {
        focusBefore = active;
      }
      return;
    }
    const target = focusBefore;
    focusBefore = null;
    // A request set aside has a next place to go even when nothing had focus.
    if (!target && !untrack(() => deferred)) return;
    void tick().then(() => {
      if (target?.isConnected && !target.matches(":disabled")) target.focus();
      else document.querySelector<HTMLElement>(".pending-inbox button")?.focus();
    });
  });

  // Keep the safe choice focused without scrolling the question out of view.
  async function focusSafeChoice() {
    await tick();
    denyButton?.focus({ preventScroll: true });
    if (dialog) dialog.scrollTop = 0;
  }

  onMount(() => {
    const unlistenRequest = listenHostEvent<ChromeRequest>("trusted-chrome:request", (request) => {
      queue = [...queue, request];
      deferred = false;
      activeInteraction ??= "approval";
    });
    const unlistenNotice = listenHostEvent<TrustedNoticeRecord>("trusted-chrome:notice", (notice) => {
      appendTrustedNotice(notice);
      notices = [...notices, notice].slice(-5);
      setTimeout(() => {
        notices = notices.filter((entry) => entry.sequence !== notice.sequence);
      }, 6000);
    });
    const unlistenExpired = listenHostEvent<number>("trusted-chrome:request-expired", (requestId) => {
      queue = queue.filter((request) => request.request_id !== requestId);
      activeInteraction = queue.length > 0 ? "approval" : oauthQueue.length > 0 ? "oauth" : null;
      void loadTimedOut();
    });
    const unlistenResolved = listenHostEvent<{ request_id: number; approved: boolean }>(
      "trusted-chrome:request-resolved",
      ({ request_id, approved }) => {
        // This window's own answer is handled where it was given.
        if (request_id === decidingId) return;
        closeSettled(request_id, approved ? "answered-allow" : "answered-deny");
      },
    );
    const clock = setInterval(() => (now = Date.now()), 1000);
    void loadTimedOut();
    const unlistenOAuth = listenHostEvent<LlmOAuthEvent>("trusted-chrome:oauth", (event) => {
      oauthQueue = applyOAuthEvent(oauthQueue, event);
      if (event.kind === "cancelled") {
        recordOAuthSessionResult({ sessionId: event.session_id, status: "cancelled", message: null });
        forgetStartedOAuthSession(event.session_id);
        advance();
        return;
      }
      if (event.kind === "completed" || event.kind === "failed") {
        recordOAuthSessionResult({
          sessionId: event.session_id,
          status: event.kind,
          message: event.kind === "failed" ? event.message : null,
        });
      }
      if (oauthQueue.length > 0) {
        activeInteraction ??= "oauth";
        deferred = false;
      }
    });
    const unlistenDownload = listenHostEvent<HostDownloadEvent>("host-download:event", (event) => {
      const id = ++nextDownloadNoticeId;
      const notice: DownloadNotice = event.kind === "requested"
        ? {
            id,
            fileName: event.file_name,
            message: `Saving ${event.file_name} to ${event.directory}`,
            status: "pending",
          }
        : event.kind === "finished" && event.success
          ? {
              id,
              fileName: event.file_name,
              message: `Saved ${event.file_name} to ${event.directory}`,
              status: "success",
            }
          : event.kind === "finished"
            ? {
                id,
                fileName: event.file_name,
                message: `Could not save ${event.file_name}`,
                status: "failure",
              }
            : {
                id,
                fileName: event.file_name,
                message: `Could not save ${event.file_name}: ${event.error}`,
                status: "failure",
              };
      const retained = event.kind === "finished"
        ? downloadNotices.filter(
            (entry) => entry.status !== "pending" || entry.fileName !== event.file_name,
          )
        : downloadNotices;
      downloadNotices = [...retained, notice].slice(-5);
      setTimeout(() => {
        downloadNotices = downloadNotices.filter((entry) => entry.id !== id);
      }, 6000);
    });
    const unsubscribeStarted = startedOAuthSessions.subscribe((sessions) => {
      for (const sessionId of sessions) {
        if (oauthQueue.some((session) => session.sessionId === sessionId)) continue;
        // A sign-in can end before its start call has returned here.
        const ended = get(oauthSessionResults).find((result) => result.sessionId === sessionId);
        if (ended?.status === "cancelled") continue;
        oauthQueue = registerOAuthSession(oauthQueue, sessionId);
        if (ended) {
          oauthQueue = applyOAuthEvent(oauthQueue, ended.status === "completed"
            ? { kind: "completed", session_id: sessionId }
            : { kind: "failed", session_id: sessionId, message: ended.message ?? "" });
        }
        activeInteraction ??= "oauth";
      }
    });
    Promise.all([
      unlistenRequest,
      unlistenNotice,
      unlistenExpired,
      unlistenResolved,
      unlistenOAuth,
      unlistenDownload,
    ]).then(() => {
      onReady();
      void refreshRoutineApprovals();
      routinePoller = setInterval(() => void refreshRoutineApprovals(), 5000);
    });
    const unsubscribeReview = routineReview.subscribe((runId) => {
      if (runId !== null) void openRoutineApproval(runId);
    });
    return () => {
      unlistenRequest.then((unlisten) => unlisten());
      unlistenNotice.then((unlisten) => unlisten());
      unlistenExpired.then((unlisten) => unlisten());
      unlistenResolved.then((unlisten) => unlisten());
      clearInterval(clock);
      unlistenOAuth.then((unlisten) => unlisten());
      unlistenDownload.then((unlisten) => unlisten());
      unsubscribeStarted();
      unsubscribeReview();
      if (routinePoller !== null) clearInterval(routinePoller);
    };
  });

  let inboxVersion = 0;
  async function refreshRoutineApprovals() {
    if (routineApprovalBusy) return;
    const version = ++inboxVersion;
    try {
      const pending = await listRoutineApprovals();
      if (version !== inboxVersion) return;
      const previous = routineApprovals[0]?.run_id;
      const selected = pending.find((item) => item.run_id === previous);
      routineApprovals = selected ? [selected, ...pending.filter((item) => item !== selected)] : pending;
      if (pending.length === 0) reviewingRoutines = false;
      if (previous && !selected && reviewingRoutines && !deferred && activeInteraction === null) {
        explainSettled("That routine request was answered elsewhere or has expired.");
        holdAnswers();
      }
      if (!selected) routineApprovalError = null;
    } catch (failure) {
      if (version !== inboxVersion) return;
      // The inbox is an optional bundled-app view; do not replace the
      // authoritative trusted-chrome queue when the routine endpoint is busy.
      routineApprovalError = String(failure);
    }
  }

  function deferCurrent() {
    // Keep the request pending. The owner can reopen it from the visible inbox
    // banner without accidentally denying it or losing keyboard context.
    deferred = true;
    activeInteraction = null;
  }

  function reviewPending() {
    deferred = false;
    activeInteraction = queue.length > 0 ? "approval" : oauthQueue.length > 0 ? "oauth" : null;
    if (activeInteraction === null) reviewingRoutines = true;
  }

  // The Routines page asks for one request; this dialog still does the asking.
  async function openRoutineApproval(runId: string) {
    routineReview.set(null);
    await refreshRoutineApprovals();
    const wanted = routineApprovals.find((item) => item.run_id === runId);
    if (!wanted) return;
    routineApprovals = [wanted, ...routineApprovals.filter((item) => item !== wanted)];
    deferred = false;
    reviewingRoutines = true;
  }

  async function decideRoutine(approved: boolean) {
    if (!currentRoutineApproval || routineApprovalBusy || settling) return;
    const runId = currentRoutineApproval.run_id;
    ++inboxVersion;
    routineApprovalBusy = true;
    routineApprovalError = null;
    try {
      await resolveRoutineApproval(runId, approved);
      approvalsAnswered.update((count) => count + 1);
      routineApprovals = routineApprovals.filter((item) => item.run_id !== runId);
      if (routineApprovals.length === 0) reviewingRoutines = false;
    } catch (failure) {
      routineApprovalError = String(failure);
    } finally {
      routineApprovalBusy = false;
    }
  }

  // Send one answer and leave the queue only once it actually landed. A dropped
  // Deny on a trust boundary must never look like it succeeded.
  async function answer(requestId: number, send: () => Promise<ApprovalResolution>) {
    deciding = true;
    decidingId = requestId;
    decisionError = null;
    try {
      const resolution = await send();
      approvalsAnswered.update((count) => count + 1);
      if (resolution && resolution !== "recorded") {
        closeSettled(requestId, resolution);
        return;
      }
      queue = queue.filter((request) => request.request_id !== requestId);
      advance();
    } catch (failure) {
      decisionError = String(failure);
    } finally {
      deciding = false;
      decidingId = null;
    }
  }

  async function decide(approved: boolean) {
    if (!current || deciding || settling) return;
    const requestId = current.request_id;
    await answer(requestId, () => resolveApproval(requestId, approved));
  }

  // Answer a batched install checklist in one decision. Approving issues the
  // grants the user left checked (the app installs with whatever it is given);
  // denying refuses everything, including the app's event feed.
  async function decideInstall(approve: boolean) {
    if (!current || current.kind !== "install-approval" || deciding || settling) return;
    const requestId = current.request_id;
    const grantApprovals = approve
      ? current.prompt.grants.map((_, index) => installSelections[index] ?? false)
      : current.prompt.grants.map(() => false);
    const eventApproved = current.prompt.event ? approve : null;
    await answer(requestId, () => resolveInstallApproval(requestId, eventApproved, grantApprovals));
  }

  // Granting an empty selection would do nothing and say nothing.
  const nothingSelected = $derived(
    current?.kind === "install-approval" &&
      !current.prompt.event &&
      !installSelections.some(Boolean),
  );

  // A fresh request clears any stale error and moves focus to Deny (the safe
  // default), so keyboard users land inside the dialog on the non-committing
  // choice.
  $effect(() => {
    if (!current) return;
    current.request_id;
    decisionError = null;
    if (current.kind === "install-approval") {
      // Narrow grants start checked (the app needs them to be useful), but
      // broad wildcard grants start unchecked so the widest access is only ever
      // granted by a deliberate click, never by inertia.
      installSelections = current.prompt.grants.map(
        (grant) => !scopeSummary(grant.scope).wildcard && !dataScopeIsBroad(grant.data_scope),
      );
    }
    void focusSafeChoice();
  });

  $effect(() => {
    if (!currentRoutineApproval) return;
    currentRoutineApproval.run_id;
    void focusSafeChoice();
  });

  $effect(() => {
    // A parked routine request keeps nobody waiting until its dialog is open.
    setPendingChromeRequests(queue.length + oauthQueue.length + (currentRoutineApproval ? 1 : 0));
  });

  $effect(() => {
    if (!currentOAuth) return;
    currentOAuth.sessionId;
    const prompt = currentOAuth.prompt?.value;
    // A browser sign-in redirects to the host machine, which a remote browser is not on.
    oauthValue = isRemoteTransport() && prompt?.type === "select"
      && prompt.options.some((option) => option.id === DEVICE_CODE)
      ? DEVICE_CODE
      : "";
    oauthError = null;
    void tick().then(() => {
      const promptControl = oauthPrompt?.querySelector<HTMLInputElement>("input");
      (currentOAuth.prompt ? promptControl : oauthCancelButton)?.focus();
    });
  });

  async function openSignInPage(url: string) {
    oauthError = null;
    try {
      await openExternalUrl(url);
    } catch (failure) {
      oauthError = `Could not open the sign-in page. ${String(failure)}`;
    }
  }

  async function submitOAuthPrompt() {
    if (!currentOAuth?.prompt || oauthBusy || oauthValue.trim() === "") return;
    oauthBusy = true;
    oauthError = null;
    try {
      await resolveLlmOAuthPrompt(
        currentOAuth.sessionId,
        currentOAuth.prompt.promptId,
        oauthValue,
        false,
      );
      oauthQueue = oauthQueue.map((session) => session.sessionId === currentOAuth.sessionId
        ? { ...session, prompt: null, progress: "Waiting for the sign-in provider…" }
        : session);
      oauthValue = "";
    } catch (failure) {
      oauthError = `Your response didn't go through. ${String(failure)}`;
    } finally {
      oauthBusy = false;
    }
  }

  async function cancelOAuth() {
    if (!currentOAuth || oauthBusy) return;
    oauthBusy = true;
    oauthError = null;
    try {
      await cancelLlmOAuth(currentOAuth.sessionId);
      closeOAuth(currentOAuth.sessionId);
    } catch (failure) {
      oauthError = `Cancellation didn't go through. ${String(failure)}`;
    } finally {
      oauthBusy = false;
    }
  }

  async function cancelOAuthPrompt() {
    if (!currentOAuth?.prompt || oauthBusy) return;
    oauthBusy = true;
    oauthError = null;
    try {
      await resolveLlmOAuthPrompt(
        currentOAuth.sessionId,
        currentOAuth.prompt.promptId,
        null,
        true,
      );
      oauthQueue = oauthQueue.map((session) => session.sessionId === currentOAuth.sessionId
        ? { ...session, prompt: null, progress: "Cancelling sign-in…" }
        : session);
      oauthValue = "";
    } catch (failure) {
      oauthError = `Cancellation didn't go through. ${String(failure)}`;
    } finally {
      oauthBusy = false;
    }
  }

  function closeOAuth(sessionId: string) {
    oauthQueue = oauthQueue.filter((session) => session.sessionId !== sessionId);
    activeInteraction = oauthQueue.length > 0 ? "oauth" : queue.length > 0 ? "approval" : null;
    forgetStartedOAuthSession(sessionId);
    oauthValue = "";
    oauthError = null;
  }

  function handleKeydown(event: KeyboardEvent) {
    if (event.key === "Escape") {
      // Escape never answers: it sets the request aside, like "Review later",
      // and the pending notice says that it is still waiting.
      event.preventDefault();
      if (current || currentRoutineApproval) {
        deferCurrent();
      } else if (currentOAuth?.status === "completed" || currentOAuth?.status === "failed") {
        closeOAuth(currentOAuth.sessionId);
      } else {
        void cancelOAuth();
      }
      return;
    }
    if (event.key !== "Tab" || !dialog) return;
    const focusable = dialog.querySelectorAll<HTMLElement>(
      "button:not(:disabled), input:not(:disabled), select:not(:disabled), [href], [tabindex]:not([tabindex='-1'])",
    );
    if (focusable.length === 0) return;
    const first = focusable[0];
    const last = focusable[focusable.length - 1];
    if (event.shiftKey && document.activeElement === first) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && document.activeElement === last) {
      event.preventDefault();
      first.focus();
    }
  }

  function openNoticeActivity(notice: TrustedNoticeRecord) {
    if (notice.notice.kind !== "grant-use") return;
    openActivity(notice.notice.run_id, notice.notice.grant_id);
  }

  function openNoticePermission(notice: TrustedNoticeRecord) {
    if (notice.notice.kind !== "grant-use") return;
    openPermission(notice.notice.grant_id);
  }
</script>

{#snippet origin(subject: ReturnType<typeof appSubject>)}
  {#if subject.provenance || subject.selfNamed}
    <p class="detail origin">
      {subject.name}: {subject.provenance ?? "Not installed yet"}.{subject.selfNamed
        ? " It chose this name itself."
        : ""}
    </p>
  {/if}
{/snippet}

{#snippet exactIds(rows: [string, string][])}
  <details class="approval-details">
    <summary>Ids and details</summary>
    <dl>
      {#each rows as [label, value]}
        <dt>{label}</dt>
        <dd><code>{value}</code></dd>
      {/each}
    </dl>
  </details>
{/snippet}

{#if current}
  <div class="chrome-backdrop">
    <div
      class="chrome-dialog"
      role="alertdialog"
      aria-modal="true"
      aria-labelledby="chrome-title"
      aria-describedby="chrome-body"
      bind:this={dialog}
      onkeydown={handleKeydown}
      tabindex="-1"
    >
      <div class="chrome-top">
        <div class="chrome-badge">Requested through Kestral</div>
        {#if queue.length > 1}
          <span class="queue-count">Request 1 of {queue.length}</span>
        {/if}
      </div>
      <div id="chrome-body">
        {#if current.kind === "grant-issuance" && scope}
          {@const holder = appSubject(current.prompt.app_id, current.prompt.app_display_name, directory)}
          {@const provider = appSubject(current.prompt.scope.provider, current.prompt.scope.provider, directory)}
          {@const title = current.prompt.scope.kind === "exact-capability"
            ? hostActionTitle({ provider: current.prompt.scope.provider, capability: current.prompt.scope.capability })
            : null}
          {@const data = scopeText(current.prompt.data_scope, provider.id, directory)}
          <h2 id="chrome-title">Permission request</h2>
          <p>
            <strong>{holder.name}</strong> is asking for a permission that stays.
          </p>
          {@render origin(holder)}
          <p class="grant-scope" class:wildcard={scope.wildcard || dataScopeIsBroad(current.prompt.data_scope)}>
            {title ?? scope.text}{provider.id === holder.id ? "" : ` · ${provider.name}`}
            {#if !title}<code>{scope.code}</code>{/if}
          </p>
          <p class="detail">Data scope: {data.summary}</p>
          {#key current.request_id}
            <StoredEntries ids={data.ids} appName={installedName} />
          {/key}
          {#if scope.wildcard || dataScopeIsBroad(current.prompt.data_scope)}
            <p class="scope-warning">
              {scope.wildcard
                ? "This is broad access, not a single action."
                : "Broad data access, including resources added later."}
            </p>
          {/if}
          <p class="consequence">{conditionSummary(current.prompt.condition)}</p>
          <p class="consequence">{durationSummary(current.prompt.duration)}</p>
          <p class="detail"><span class="attribution">Reason given:</span> {current.prompt.reason}</p>
          {@render exactIds([["App", holder.id], ["Action", scope.code], ...resourceRows(data.ids, directory)])}
        {:else if current.kind === "event-subscription"}
          <h2 id="chrome-title">Event subscription request</h2>
          {@const holder = appSubject(current.prompt.app_id, current.prompt.app_display_name, directory)}
          <p>
            <strong>{holder.name}</strong> wants to be notified about these host events:
          </p>
          {@render origin(holder)}
          <ul class="topic-list">
            {#each current.prompt.topics as topic}
              <li><code>{topic}</code></li>
            {/each}
          </ul>
        {:else if current.kind === "capability-approval"}
          {@const holder = appSubject(current.prompt.app_id, current.prompt.app_display_name, directory)}
          {@const ref = current.prompt.capability}
          {@const provider = appSubject(ref.provider, ref.provider, directory)}
          {@const title = hostActionTitle(ref)}
          {@const data = scopeText(current.prompt.data_scope, provider.id, directory)}
          {@const facts = current.facts}
          {@const mentioned = mentionedSubjects(current.prompt.input_summary, directory)}
          <h2 id="chrome-title">Allow this action once?</h2>
          <p>
            <strong>{holder.name}</strong> wants to
            {#if title}<strong>{title.toLowerCase()}</strong>{:else}use {provider.id === holder.id ? "its" : "the"} action <strong>{humanName(ref.capability)}</strong>{/if}{provider.id === holder.id ? "" : ` with ${provider.name}`},
            one time.
          </p>
          {@render origin(holder)}
          {#if provider.id !== holder.id}{@render origin(provider)}{/if}
          <InputFacts {facts} providerName={provider.name} />
          {#each mentioned.filter((subject) => !data.ids.includes(subject.id)) as subject (subject.id)}
            <p class="detail">The input refers to: {subject.name}</p>
          {/each}
          <p class="consequence">
            Provider-declared effect: {capabilityEffectSummary(current.prompt.effect)}
          </p>
          <p class="detail">Data scope: {data.summary}</p>
          {#key current.request_id}
            <StoredEntries ids={[...data.ids, ...mentioned.map((subject) => subject.id)]} appName={installedName} />
          {/key}
          {#if !title}
            <p class="detail">
              <span class="attribution">The app describes this action as:</span>
              {firstSentence(current.prompt.capability_description)}
            </p>
          {/if}
          {#if current.prompt.goal !== `Invoke ${ref.provider}/${ref.capability}`}
            <p class="detail"><span class="attribution">The app says:</span> {current.prompt.goal}</p>
          {/if}
          {@const requestId = current.request_id}
          {#key requestId}
            <ExactInput
              text={current.prompt.input_summary}
              truncated={current.prompt.input_summary_truncated}
              summarised={isSummarised(facts)}
              loadAll={() => getApprovalInput(requestId)}
            />
          {/key}
          {@render exactIds([
            ["App", holder.id],
            ["Action", `${ref.provider}/${ref.capability}`],
            ...(title || firstSentence(current.prompt.capability_description) === current.prompt.capability_description
              ? []
              : [["Full description", current.prompt.capability_description] as [string, string]]),
            ...resourceRows(data.ids, directory),
            ...mentioned
              .filter((subject) => !data.ids.includes(subject.id))
              .map((subject): [string, string] => [subject.name, subject.id]),
          ])}
        {:else if current.kind === "install-approval"}
          {@const feedOnly = current.prompt.grants.length === 0 && current.prompt.app_id.startsWith("routines.feed.")}
          {@const installing = appSubject(current.prompt.app_id, current.prompt.app_display_name, directory)}
          {#if !feedOnly && current.prompt.grants.length === 0}
            <h2 id="chrome-title">Event subscription request</h2>
            <p><strong>{installing.name}</strong> wants to be told about host events. It asks for no permissions.</p>
            {@render origin(installing)}
          {:else if feedOnly}
            <h2 id="chrome-title">Let routines react to events</h2>
            <p>The routine you are saving starts when these events happen.</p>
          {:else}
            <h2 id="chrome-title">Review requested permissions</h2>
            <p>
              Review the full request together. Uncheck anything you'd rather withhold.
            </p>
          {/if}
          <ul class="grant-checklist">
            {#each current.prompt.grants as grant, index (index)}
              {@const grantScope = scopeSummary(grant.scope)}
              {@const holder = appSubject(grant.app_id, grant.app_display_name, directory)}
              {@const provider = appSubject(
                grant.scope.provider,
                grant.scope.provider === current.prompt.app_id ? current.prompt.app_display_name : grant.scope.provider,
                directory,
              )}
              {@const title = grant.scope.kind === "exact-capability"
                ? hostActionTitle({ provider: grant.scope.provider, capability: grant.scope.capability })
                : null}
              {@const data = scopeText(grant.data_scope, provider.id, directory)}
              <li class="grant-item" class:wildcard={grantScope.wildcard || dataScopeIsBroad(grant.data_scope)}>
                <label>
                  <input type="checkbox" bind:checked={installSelections[index]} disabled={deciding} />
                  <span class="grant-body">
                    <span class="grant-holder">
                      {#if grant.app_id === current.prompt.app_id}
                        For {holder.name}{holder.provenance && !directory.incomplete ? ` · ${holder.provenance}` : ""}
                      {:else}
                        Let {holder.name} use {provider.name}{provider.selfNamed ? ` (${provider.id})` : ""}{holder.provenance && !directory.incomplete ? ` · ${holder.name}: ${holder.provenance}` : ""}
                      {/if}
                    </span>
                    <span class="grant-headline">
                      {title ?? grantScope.text}{provider.id === holder.id ? "" : ` · ${provider.name}`}
                      {#if !title}<code>{grantScope.code}</code>{/if}
                    </span>
                    <span class="grant-datascope">Data scope: {data.summary}</span>
                    {#if grantScope.wildcard || dataScopeIsBroad(grant.data_scope)}
                      <span class="scope-warning">
                        {grantScope.wildcard
                          ? "Broad access, not a single action."
                          : "Broad data access, including resources added later."}
                      </span>
                    {/if}
                    <span class="grant-consequence">{conditionSummary(grant.condition)} · {durationSummary(grant.duration)}</span>
                    <span class="detail">Reason given: {grant.reason}</span>
                  </span>
                </label>
                {#key current.request_id}
                  <StoredEntries ids={data.ids} appName={installedName} />
                {/key}
              </li>
            {/each}
          </ul>
          {@render exactIds([
            ["App", current.prompt.app_id],
            ...current.prompt.grants.flatMap((grant): [string, string][] => [
              ["Action", scopeSummary(grant.scope).code],
              ...(grant.data_scope.kind === "resources"
                ? resourceRows(grant.data_scope.resource_ids, directory)
                : []),
            ]),
          ])}
          {#if current.prompt.event}
            <p class="detail event-note">
              {current.prompt.app_id.startsWith("routines.feed.")
                ? "Routines will be told about these events:"
                : "Installing also subscribes it to these host events (required to install):"}
            </p>
            <ul class="topic-list">
              {#each current.prompt.event.topics as topic}
                <li><code>{topic}</code></li>
              {/each}
            </ul>
          {/if}
        {/if}
      </div>

      {#if decisionError}
        <p class="decision-error" role="alert">
          Your response didn't go through. {decisionError}
        </p>
      {/if}

      {#if nothingSelected}
        <p class="detail" id="chrome-nothing-selected">
          Tick a permission to grant it, or choose “{denyLabel()}”.
        </p>
      {/if}

      <p class="timeout-note">Left unanswered, this is denied automatically in {timeLeft(current.expires_at, APPROVAL_SECONDS)}.</p>

      <div class="chrome-actions">
        <button class="defer" type="button" onclick={deferCurrent} disabled={deciding}>
          Review later
        </button>
        <button
          class="deny"
          bind:this={denyButton}
          onclick={() => (current?.kind === "install-approval" ? decideInstall(false) : decide(false))}
          disabled={deciding}
        >
          {denyLabel()}
        </button>
        <button
          class="approve"
          onclick={() => (current?.kind === "install-approval" ? decideInstall(true) : decide(true))}
          disabled={deciding || nothingSelected}
          aria-describedby={nothingSelected ? "chrome-nothing-selected" : undefined}
        >
          {deciding ? "Working…" : approveLabel(
            current.kind === "install-approval" && current.prompt.grants.length === 0 ? "event-subscription" : current.kind,
          )}
        </button>
      </div>
    </div>
  </div>
{/if}

{#if currentRoutineApproval}
  {#key currentRoutineApproval.run_id}
  <div class="chrome-backdrop">
    <div
      class="chrome-dialog"
      role="alertdialog"
      aria-modal="true"
      aria-labelledby="routine-approval-title"
      bind:this={dialog}
      onkeydown={handleKeydown}
      tabindex="-1"
    >
      <div class="chrome-top">
        <div class="chrome-badge">Routine approval inbox</div>
        {#if routineApprovals.length > 1}<span class="queue-count">Request 1 of {routineApprovals.length}</span>{/if}
      </div>
      <div id="routine-approval-body">
        <h2 id="routine-approval-title">Allow this routine action?</h2>
        {#if currentRoutineApproval}
        {@const holder = appSubject(currentRoutineApproval.holder, currentRoutineApproval.holder, directory)}
        {@const ref = currentRoutineApproval.capability}
        {@const provider = appSubject(ref.provider, ref.provider, directory)}
        {@const title = hostActionTitle(ref)}
        <p><strong>{currentRoutineApproval.routine_name}</strong> wants to {#if title}<strong>{title.toLowerCase()}</strong>{:else}use the action <strong>{humanName(ref.capability)}</strong>{/if} with {provider.name}.</p>
        {@render origin(provider)}
        {#if currentRoutineApproval.origin === "step"}
          <p class="detail">This is one step of a running routine. The routine waits for your answer.</p>
        {:else if currentRoutineApproval.origin === "interrupted-step"}
          <p class="detail">Kestral restarted while this step was waiting. Allowing it runs only this step, once. The interrupted routine Run will not continue.</p>
        {/if}
        <p class="detail">Permission holder: {holder.name}</p>
        {#if !title}
          <p class="detail"><span class="attribution">The app describes this action as:</span> {firstSentence(currentRoutineApproval.description)}</p>
        {/if}
        <p class="detail">Provider-declared effect: {capabilityEffectSummary(currentRoutineApproval.effect)}</p>
        {@const data = scopeText(currentRoutineApproval.data_scope, provider.id, directory)}
        {@const mentioned = mentionedSubjects(JSON.stringify(currentRoutineApproval.input), directory)
          .filter((subject) => !data.ids.includes(subject.id))}
        <p class="detail">Data scope: {data.summary}</p>
        {#each mentioned as subject (subject.id)}
          <p class="detail">The input refers to: {subject.name}</p>
        {/each}
        {#key currentRoutineApproval.run_id}
          <StoredEntries ids={[...data.ids, ...mentioned.map((subject) => subject.id)]} appName={installedName} />
        {/key}
        <InputFacts facts={currentRoutineApproval.facts} providerName={provider.name} />
        <ExactInput
          text={JSON.stringify(currentRoutineApproval.input, null, 2)}
          summarised={isSummarised(currentRoutineApproval.facts)}
        />
        {@render exactIds([
          ["Permission holder", holder.id],
          ["Action", `${ref.provider}/${ref.capability}`],
          ...resourceRows(data.ids, directory),
          ...mentioned.map((subject): [string, string] => [subject.name, subject.id]),
        ])}
        {/if}
        <p class="detail">Expires: <time datetime={currentRoutineApproval.expires_at}>{new Date(currentRoutineApproval.expires_at).toLocaleString()}</time></p>
        {#if routineApprovalError}<p class="decision-error" role="alert">{routineApprovalError}</p>{/if}
      </div>
      <p class="timeout-note">Left unanswered, this expires in {timeLeft(currentRoutineApproval.expires_at)}.</p>
      <div class="chrome-actions">
        <button class="defer" type="button" onclick={deferCurrent} disabled={routineApprovalBusy}>
          Review later
        </button>
        <button bind:this={denyButton} class="deny" onclick={() => void decideRoutine(false)} disabled={routineApprovalBusy}>Deny</button>
        <button class="approve" onclick={() => void decideRoutine(true)} disabled={routineApprovalBusy}>{routineApprovalBusy ? "Working…" : "Allow once"}</button>
      </div>
    </div>
  </div>
  {/key}
{/if}

{#if (deferred && (queue.length > 0 || oauthQueue.length > 0 || routineApprovals.length > 0))
  || (!reviewingRoutines && activeInteraction === null && routineApprovals.length > 0)}
  <div class="pending-inbox" role="status" aria-live="polite">
    <span>
      {queue.length + oauthQueue.length + routineApprovals.length}
      pending trusted approval{queue.length + oauthQueue.length + routineApprovals.length === 1 ? "" : "s"}
    </span>
    {#if queue.length > 0}
      <span class="pending-hint">
        Whatever is waiting for this answer stays unavailable. Denied automatically in {timeLeft(queue[0].expires_at, APPROVAL_SECONDS)}.
      </span>
    {:else if nextRoutineExpiry}
      <span class="pending-hint">
        A routine waits for your answer. The next request expires in {timeLeft(nextRoutineExpiry)}.
      </span>
    {/if}
    <button type="button" class="approve" onclick={reviewPending}>Review pending approvals</button>
  </div>
{/if}

{#if currentOAuth}
  <div class="chrome-backdrop">
    <div
      class="chrome-dialog"
      role="alertdialog"
      aria-modal="true"
      aria-labelledby="oauth-title"
      aria-describedby="oauth-body"
      bind:this={dialog}
      onkeydown={handleKeydown}
      tabindex="-1"
    >
      <div class="chrome-top">
        <div class="chrome-badge">Requested through Kestral</div>
        {#if oauthQueue.length + queue.length > 1}
          <span class="queue-count">Interaction 1 of {oauthQueue.length + queue.length}</span>
        {/if}
      </div>
      <div id="oauth-body">
        <h2 id="oauth-title">
          {currentOAuth.status === "completed" ? "Sign-in complete" : "Model account sign-in"}
        </h2>
        <p>
          Browser sign-in grants model-account access to this local host. Continue only if you
          recognize and trust the provider page.
        </p>

        {#if currentOAuth.authUrl}
          {#if currentOAuth.authUrl.instructions}
            <p class="detail">{currentOAuth.authUrl.instructions}</p>
          {/if}
          <div class="recovery-block">
            <span>Sign-in URL</span>
            <code>{currentOAuth.authUrl.url}</code>
            <button type="button" class="approve" onclick={() => openSignInPage(currentOAuth.authUrl!.url)}>
              Open sign-in page
            </button>
          </div>
        {/if}

        {#if currentOAuth.deviceCode}
          <div class="recovery-block">
            <span>Device code</span>
            <strong class="device-code">{currentOAuth.deviceCode.userCode}</strong>
            <span>Verification URL</span>
            <code>{currentOAuth.deviceCode.verificationUri}</code>
            <button type="button" class="approve" onclick={() => openSignInPage(currentOAuth.deviceCode!.verificationUri)}>
              Open sign-in page
            </button>
          </div>
        {/if}

        {#if currentOAuth.prompt}
          <form bind:this={oauthPrompt} class="oauth-prompt" onsubmit={(event) => { event.preventDefault(); void submitOAuthPrompt(); }}>
            {#if currentOAuth.prompt.value.type === "select"}
              <fieldset>
                <legend>{currentOAuth.prompt.value.message}</legend>
                {#each currentOAuth.prompt.value.options as option (option.id)}
                  <label class="radio-option">
                    <input
                      type="radio"
                      name="oauth-option"
                      value={option.id}
                      bind:group={oauthValue}
                      disabled={oauthBusy}
                    />
                    <span><strong>{optionLabel(option.label)}</strong>{#if option.description}<small>{option.description}</small>{/if}</span>
                  </label>
                {/each}
              </fieldset>
            {:else}
              <label>
                {currentOAuth.prompt.value.message}
                <input
                  type={currentOAuth.prompt.value.type === "secret" ? "password" : "text"}
                  placeholder={currentOAuth.prompt.value.placeholder ?? undefined}
                  bind:value={oauthValue}
                  autocomplete="off"
                  disabled={oauthBusy}
                />
              </label>
            {/if}
            <div class="chrome-actions">
              <button type="button" class="deny" bind:this={oauthCancelButton} onclick={cancelOAuthPrompt} disabled={oauthBusy}>Cancel</button>
              <button type="submit" class="approve" disabled={oauthBusy || oauthValue.trim() === ""}>Continue</button>
            </div>
          </form>
        {:else if currentOAuth.status === "completed"}
          <p class="completion" role="status" aria-live="assertive">
            Your model account is connected. The credential is stored by the host and is not shown here.
          </p>
        {:else if currentOAuth.status === "failed"}
          <p class="decision-error" role="alert">Sign-in failed. {currentOAuth.failure}</p>
        {:else if currentOAuth.progress}
          <p class="oauth-progress" role="status">{currentOAuth.progress}</p>
        {/if}
      </div>

      {#if oauthError}
        <p class="decision-error" role="alert">{oauthError}</p>
      {/if}

      {#if !currentOAuth.prompt}
        <div class="chrome-actions">
          {#if currentOAuth.status === "completed" || currentOAuth.status === "failed"}
            <button type="button" class="deny" bind:this={oauthCancelButton} onclick={() => closeOAuth(currentOAuth.sessionId)}>Close</button>
          {:else}
            <button type="button" class="deny" bind:this={oauthCancelButton} onclick={cancelOAuth} disabled={oauthBusy}>Cancel</button>
          {/if}
        </div>
      {/if}
    </div>
  </div>
{/if}

<div class="notices" role="status" aria-live="polite">
  {#each settledNotices as notice (notice.id)}
    <div class="download-notice">{notice.message}</div>
  {/each}
  {#each downloadNotices as notice (notice.id)}
    <div class="download-notice {notice.status}">{notice.message}</div>
  {/each}
  {#each timedOut as request (request.request_id)}
    <div class="notice">
      <span>
        Nobody answered the permission request from
        <strong>{request.prompt.app_display_name}</strong> in time, so it was denied.
      </span>
      <button type="button" class="notice-link" onclick={() => reviewTimedOut(request)}>
        Open Permissions
      </button>
      <button type="button" class="notice-link" onclick={() => void dismissTimedOut(request.request_id)}>
        Dismiss
      </button>
    </div>
  {/each}
  {#each notices as notice (notice.sequence)}
    <div class="notice">
      {#if notice.notice.kind === "grant-use"}
        <button
          type="button"
          class="notice-link"
          onclick={() => openNoticeActivity(notice)}
          title={`${notice.notice.app_id}: ${notice.notice.capability.provider}/${notice.notice.capability.capability}`}
          aria-label={`View activity: ${grantUseLabel(notice.notice, { apps: $apps, identities: $identities })}`}
        >
          {grantUseLabel(notice.notice, { apps: $apps, identities: $identities })}
        </button>
          <button
            type="button"
            class="notice-settings"
            onclick={() => openNoticePermission(notice)}
            aria-label={`Open the permission used by ${holderLabel(notice.notice.app_id, { apps: $apps, identities: $identities })}`}
            title="Open permission settings"
          >
            <svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true">
              <path d="M12 15.5a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7Z" />
              <path d="M19.4 15a1.7 1.7 0 0 0 .34 1.88l.06.06-2.86 2.86-.06-.06A1.7 1.7 0 0 0 15 19.4a1.7 1.7 0 0 0-1 .6 1.7 1.7 0 0 0-.4 1.1V21H9.5v-.1A1.7 1.7 0 0 0 8.4 19.4a1.7 1.7 0 0 0-1.88.34l-.06.06-2.86-2.86.06-.06A1.7 1.7 0 0 0 4 15a1.7 1.7 0 0 0-.6-1 1.7 1.7 0 0 0-1.1-.4H2V9.5h.3A1.7 1.7 0 0 0 4 8.4a1.7 1.7 0 0 0-.34-1.88l-.06-.06L6.46 3.6l.06.06A1.7 1.7 0 0 0 8.4 4a1.7 1.7 0 0 0 1-.6A1.7 1.7 0 0 0 9.8 2H14v.3A1.7 1.7 0 0 0 15 4a1.7 1.7 0 0 0 1.88-.34l.06-.06 2.86 2.86-.06.06A1.7 1.7 0 0 0 19.4 8.4a1.7 1.7 0 0 0 .6 1 1.7 1.7 0 0 0 1.1.4h.1V14h-.1a1.7 1.7 0 0 0-1.7 1Z" />
            </svg>
          </button>
      {:else if notice.notice.kind === "routine-status"}
        {@const runId = notice.notice.run_id}
        <span class="notice-text">
          <strong>{notice.notice.routine_name}</strong>: {notice.notice.message}
        </span>
        {#if runId}
          <button type="button" class="notice-link notice-run" onclick={() => openActivity(runId)}>View run</button>
        {/if}
      {:else}
        Lease conflict on {notice.notice.resource}
      {/if}
    </div>
  {/each}
</div>

<style>
  .chrome-backdrop {
    position: fixed;
    inset: 0;
    background: var(--color-scrim);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 1rem;
    box-sizing: border-box;
    z-index: 1000;
  }
  .chrome-dialog {
    background: var(--color-chrome-bg);
    color: var(--color-chrome-text);
    border: 3px solid var(--color-chrome-accent);
    border-radius: 14px;
    padding: 1.25rem 1.5rem;
    max-width: 30rem;
    max-height: 100%;
    overflow-y: auto;
    box-sizing: border-box;
    box-shadow: 0 12px 48px var(--color-shadow-strong);
  }
  .chrome-dialog:focus {
    outline: none;
  }
  .chrome-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem;
    margin-bottom: 0.75rem;
  }
  .chrome-badge {
    display: inline-block;
    background: var(--color-chrome-accent);
    color: var(--color-chrome-accent-contrast);
    font-weight: 700;
    font-size: 0.75rem;
    padding: 0.25rem 0.55rem;
    border-radius: 6px;
  }
  .queue-count {
    font-size: 0.75rem;
    color: var(--color-chrome-text-muted);
  }
  h2 {
    margin: 0 0 0.5rem;
    font-size: 1.15rem;
  }
  p {
    margin: 0 0 0.5rem;
    line-height: 1.45;
  }
  .grant-scope {
    display: grid;
    gap: 0.25rem;
    padding: 0.6rem 0.7rem;
    border-radius: 8px;
    color: var(--color-chrome-text);
    background: var(--color-chrome-panel-bg);
    border: 1px solid var(--color-chrome-panel-border);
  }
  .grant-scope.wildcard {
    font-weight: 700;
  }
  .grant-scope code {
    font-size: 0.8rem;
    color: var(--color-chrome-text-muted);
    font-weight: 400;
  }
  .scope-warning {
    color: var(--color-chrome-accent);
    font-weight: 700;
    font-size: 0.85rem;
  }
  .consequence {
    font-weight: 600;
  }
  .detail {
    color: var(--color-chrome-text-muted);
  }
  .attribution {
    font-style: italic;
  }
  .approval-details summary {
    cursor: pointer;
    min-height: 1.5rem;
  }
  .approval-details dd {
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }
  .approval-details dl {
    margin: 0.5em 0;
  }
  .approval-details dt {
    font-weight: 600;
  }
  .approval-details dd {
    margin: 0 0 0.5em;
  }
  .decision-error {
    padding: 0.5rem 0.65rem;
    border-radius: 8px;
    border: 1px solid var(--color-chrome-accent);
    color: var(--color-chrome-text);
    font-size: 0.85rem;
  }
  .grant-checklist {
    list-style: none;
    margin: 0.5rem 0;
    padding: 0;
    display: grid;
    gap: 0.6rem;
  }
  .grant-item {
    color: var(--color-chrome-text);
    border: 1px solid var(--color-chrome-panel-border);
    border-radius: 8px;
    background: var(--color-chrome-panel-bg);
  }
  .grant-item.wildcard {
    border-color: var(--color-chrome-accent);
  }
  .grant-item label {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    gap: 0.6rem;
    align-items: start;
    padding: 0.6rem 0.7rem;
    cursor: pointer;
  }
  .grant-item input[type="checkbox"] {
    margin-top: 0.15rem;
    width: 1.1rem;
    height: 1.1rem;
    cursor: pointer;
  }
  .grant-body {
    display: grid;
    gap: 0.25rem;
    min-width: 0;
  }
  .grant-holder {
    color: var(--color-chrome-text-muted);
    font-size: 0.78rem;
  }
  .grant-headline {
    font-weight: 600;
  }
  .grant-headline code {
    display: inline-block;
    margin-left: 0.35rem;
    font-size: 0.8rem;
    font-weight: 400;
    color: var(--color-chrome-text-muted);
  }
  .grant-consequence {
    font-size: 0.85rem;
    font-weight: 600;
  }
  .grant-body .detail {
    font-size: 0.85rem;
  }
  .event-note {
    margin-top: 0.75rem;
  }
  .topic-list {
    margin: 0.25rem 0 0.5rem 0;
    padding-left: 1.25rem;
    list-style: disc;
  }
  .topic-list li {
    margin-bottom: 0.2rem;
  }
  code {
    overflow-wrap: anywhere;
  }
  .timeout-note {
    margin: 0.75rem 0 0;
    color: var(--color-chrome-text-muted);
    font-size: 0.78rem;
  }
  .chrome-actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 0.75rem;
    margin-top: 1rem;
  }
  /* The answers stay in view however far the question scrolls. */
  .chrome-dialog > .chrome-actions {
    position: sticky;
    bottom: -1.25rem;
    margin-bottom: -1.25rem;
    padding: 0.75rem 0 1.25rem;
    border-top: 1px solid var(--color-chrome-panel-border);
    background: var(--color-chrome-bg);
  }
  button {
    padding: 0.45rem 1rem;
    border-radius: 8px;
    border: none;
    cursor: pointer;
    font-weight: 600;
    min-height: 2rem;
  }
  .approve {
    background: var(--color-chrome-approve);
    color: var(--color-chrome-approve-text);
  }
  .deny {
    background: var(--color-chrome-deny);
    color: var(--color-chrome-text);
  }
  .defer {
    margin-right: auto;
    background: var(--color-chrome-panel-bg);
    color: var(--color-chrome-text);
    border: 1px solid var(--color-chrome-panel-border);
  }
  .pending-hint {
    min-width: 0;
    text-align: center;
    font-size: 0.78rem;
  }
  /* In the page flow, above the shell, so it never covers the message box. */
  .pending-inbox {
    flex-shrink: 0;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: center;
    gap: 0.75rem;
    padding: 0.5rem 1rem;
    border-bottom: 1px solid var(--color-chrome-panel-border);
    background: var(--color-chrome-panel-bg);
    color: var(--color-chrome-text);
  }
  button:focus-visible {
    outline: 2px solid var(--color-chrome-text);
    outline-offset: 2px;
  }
  /* Short-lived, at the top: the message box is at the bottom. */
  .notices {
    position: fixed;
    right: 1rem;
    top: 1rem;
    max-width: calc(100vw - 2rem);
    max-height: 40vh;
    max-height: 40dvh;
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
    overflow-y: auto;
    overscroll-behavior: contain;
    z-index: 900;
  }
  .recovery-block,
  .oauth-prompt {
    display: grid;
    gap: 0.6rem;
    margin-top: 0.85rem;
    padding: 0.75rem;
    color: var(--color-chrome-text);
    border: 1px solid var(--color-chrome-panel-border);
    border-radius: 8px;
    background: var(--color-chrome-panel-bg);
    overflow-wrap: anywhere;
  }
  .recovery-block .approve {
    width: fit-content;
  }
  .device-code {
    font-size: 1.25rem;
    letter-spacing: 0.12em;
    overflow-wrap: anywhere;
  }
  .oauth-prompt label,
  .oauth-prompt fieldset {
    display: grid;
    gap: 0.45rem;
  }
  .oauth-prompt fieldset {
    min-width: 0;
    margin: 0;
    padding: 0;
    border: 0;
  }
  .oauth-prompt input[type="text"],
  .oauth-prompt input[type="password"] {
    min-width: 0;
    padding: 0.6rem 0.7rem;
    border: 1px solid var(--color-chrome-panel-border);
    border-radius: 8px;
  }
  .radio-option {
    grid-template-columns: auto minmax(0, 1fr);
    align-items: start;
    min-height: 1.5rem;
  }
  .radio-option small {
    display: block;
    color: var(--color-chrome-text-muted);
  }
  .completion,
  .oauth-progress {
    margin-top: 0.75rem;
    font-weight: 600;
  }
  .notice {
    background: var(--color-chrome-bg);
    color: var(--color-chrome-text);
    border: 2px solid var(--color-chrome-accent);
    border-radius: 10px;
    max-width: 22.5rem;
    box-sizing: border-box;
    display: flex;
    align-items: stretch;
    overflow: hidden;
  }
  .download-notice {
    max-width: min(22.5rem, 100%);
    padding: 0.65rem 0.8rem;
    border: 1px solid var(--color-accent-border);
    border-radius: 10px;
    background: var(--color-surface-raised);
    color: var(--color-text);
    box-shadow: 0 8px 24px var(--color-shadow-strong);
    overflow-wrap: anywhere;
  }
  .download-notice.success {
    border-color: var(--color-success-border);
    background: var(--color-success-soft);
    color: var(--color-success-text);
  }
  .download-notice.failure {
    border-color: var(--color-danger-border);
    background: var(--color-danger-soft);
    color: var(--color-danger-text);
  }
  .notice-link,
  .notice-settings {
    min-width: 0;
    min-height: 2.75rem;
    border-radius: 0;
    background: transparent;
    color: inherit;
  }
  .notice-text {
    flex: 1 1 auto;
    min-width: 0;
    padding: 0.5rem 0.75rem;
    overflow-wrap: anywhere;
  }
  .notice-link.notice-run {
    flex: none;
    border-left: 1px solid var(--color-chrome-panel-border);
  }
  .notice-link {
    flex: 1 1 auto;
    padding: 0.5rem 0.75rem;
    text-align: left;
  }
  .notice-settings {
    flex: 0 0 2.75rem;
    padding: 0.5rem;
    border-left: 1px solid var(--color-chrome-panel-border);
    display: grid;
    place-items: center;
  }
  .notice-settings svg {
    fill: none;
    stroke: currentColor;
    stroke-width: 1.7;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
</style>
