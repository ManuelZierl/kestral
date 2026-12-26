//! The shell's trusted chrome.
//!
//! The kernel calls this port whenever the user must decide or be told
//! something. The shell renders those prompts in kernel-owned UI (a modal
//! the frontend reserves for chrome, visually distinct from app content) and
//! blocks the requesting kernel operation until the user answers.
//!
//! Approval is never assumed: if the frontend is gone or the user does not
//! answer within the timeout, the decision is Denied.

use crate::approval_facts::{ApprovalFacts, ApprovalSources};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use tauri::{AppHandle, Emitter};

use app_host_kernel::ids::AppId;
use app_host_kernel::services::chrome::{
    ApprovalDecision, CapabilityApprovalPrompt, ChromeNotice, ChromeNoticeError,
    EventSubscriptionPrompt, GrantIssuancePrompt, InstallApprovalDecision, InstallApprovalPrompt,
    TrustedChrome,
};
use app_host_kernel::JsonObject;

mod notices;

pub(crate) use notices::TrustedNoticeStore;

const APPROVAL_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_TIMED_OUT: usize = 20;
const MAX_REMEMBERED_ANSWERS: usize = 100;

pub const CHROME_REQUEST_EVENT: &str = "trusted-chrome:request";
pub const CHROME_REQUEST_EXPIRED_EVENT: &str = "trusted-chrome:request-expired";
pub const CHROME_REQUEST_RESOLVED_EVENT: &str = "trusted-chrome:request-resolved";
pub const CHROME_NOTICE_EVENT: &str = "trusted-chrome:notice";
pub const CHROME_OAUTH_EVENT: &str = "trusted-chrome:oauth";
const MAX_TRUSTED_NOTICE_HISTORY: usize = 1000;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum OAuthPublicEvent {
    AuthUrl {
        session_id: String,
        url: String,
        instructions: Option<String>,
    },
    DeviceCode {
        session_id: String,
        user_code: String,
        verification_uri: String,
        interval_seconds: Option<u64>,
        expires_in_seconds: Option<u64>,
    },
    Progress {
        session_id: String,
        message: String,
    },
    Prompt {
        session_id: String,
        prompt_id: String,
        prompt: crate::llm_client::OAuthPrompt,
    },
    Completed {
        session_id: String,
    },
    Failed {
        session_id: String,
        message: String,
    },
    /// The person stopped it; nothing went wrong.
    Cancelled {
        session_id: String,
    },
}

impl OAuthPublicEvent {
    /// The session an event ends, if it ends one.
    pub(crate) fn ends(&self) -> Option<&str> {
        match self {
            Self::Completed { session_id }
            | Self::Failed { session_id, .. }
            | Self::Cancelled { session_id } => Some(session_id),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub enum OAuthControl {
    PromptResponse {
        prompt_id: String,
        value: Option<String>,
        cancelled: bool,
    },
    Cancel,
}

struct OAuthSession {
    sender: mpsc::Sender<OAuthControl>,
    prompt_id: Option<String>,
    cancelled: bool,
}

type OAuthPublisher = dyn Fn(&OAuthPublicEvent) -> Result<(), String> + Send + Sync;

#[derive(Default)]
pub struct PendingOAuthSessions {
    entries: Mutex<HashMap<String, OAuthSession>>,
    publisher: Mutex<Option<Arc<OAuthPublisher>>>,
}

impl PendingOAuthSessions {
    pub fn set_publisher(&self, publisher: Arc<OAuthPublisher>) -> Result<(), String> {
        let mut slot = self
            .publisher
            .lock()
            .map_err(|_| "OAuth publisher lock poisoned".to_string())?;
        if slot.is_some() {
            return Err("OAuth event publisher is already configured".into());
        }
        *slot = Some(publisher);
        Ok(())
    }

    pub fn register(
        &self,
        session_id: String,
        _connector_id: String,
        sender: mpsc::Sender<OAuthControl>,
    ) -> Result<(), String> {
        if self
            .publisher
            .lock()
            .map_err(|_| "OAuth publisher lock poisoned".to_string())?
            .is_none()
        {
            return Err("OAuth events are unavailable for this host transport".into());
        }
        let mut entries = self
            .entries
            .lock()
            .map_err(|_| "OAuth sessions lock poisoned".to_string())?;
        if entries.contains_key(&session_id) {
            return Err("OAuth session id collision".into());
        }
        entries.insert(
            session_id,
            OAuthSession {
                sender,
                prompt_id: None,
                cancelled: false,
            },
        );
        Ok(())
    }

    pub fn publish(&self, event: OAuthPublicEvent) -> Result<(), String> {
        let publisher = self
            .publisher
            .lock()
            .map_err(|_| "OAuth publisher lock poisoned".to_string())?
            .clone()
            .ok_or_else(|| "OAuth events are unavailable for this host transport".to_string())?;
        publisher(&event)
    }

    pub fn set_prompt(&self, session_id: &str, prompt_id: String) -> Result<(), String> {
        let mut entries = self
            .entries
            .lock()
            .map_err(|_| "OAuth sessions lock poisoned".to_string())?;
        let session = entries
            .get_mut(session_id)
            .ok_or_else(|| format!("no active OAuth session '{session_id}'"))?;
        session.prompt_id = Some(prompt_id);
        Ok(())
    }

    pub fn resolve_prompt(
        &self,
        session_id: &str,
        prompt_id: String,
        value: Option<String>,
        cancelled: bool,
    ) -> Result<(), String> {
        if cancelled == value.is_some() {
            return Err("provide either a prompt value or cancelled=true".into());
        }
        if value.as_ref().is_some_and(|value| value.len() > 16_384) {
            return Err("OAuth prompt response is too long".into());
        }
        let mut entries = self
            .entries
            .lock()
            .map_err(|_| "OAuth sessions lock poisoned".to_string())?;
        let session = entries
            .get_mut(session_id)
            .ok_or_else(|| format!("no active OAuth session '{session_id}'"))?;
        if session.prompt_id.as_deref() != Some(&prompt_id) {
            return Err(format!(
                "OAuth prompt '{prompt_id}' does not match session '{session_id}'"
            ));
        }
        session.prompt_id = None;
        session.cancelled |= cancelled;
        session
            .sender
            .send(OAuthControl::PromptResponse {
                prompt_id,
                value,
                cancelled,
            })
            .map_err(|_| "OAuth session has already ended".to_string())
    }

    /// Cancelling a session that has already ended, or that a restarted host
    /// never knew, succeeds: a dialog for it must always close.
    pub fn cancel(&self, session_id: &str) -> Result<(), String> {
        let mut entries = self
            .entries
            .lock()
            .map_err(|_| "OAuth sessions lock poisoned".to_string())?;
        if let Some(session) = entries.get_mut(session_id) {
            session.cancelled = true;
            let _ = session.sender.send(OAuthControl::Cancel);
        }
        Ok(())
    }

    pub(crate) fn was_cancelled(&self, session_id: &str) -> bool {
        self.entries.lock().is_ok_and(|entries| {
            entries
                .get(session_id)
                .is_some_and(|session| session.cancelled)
        })
    }

    pub fn finish(&self, session_id: &str) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.remove(session_id);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustedNoticeRecord {
    pub sequence: u64,
    pub recorded_at: DateTime<Utc>,
    #[serde(deserialize_with = "deserialize_required_option")]
    pub acknowledged_at: Option<DateTime<Utc>>,
    pub notice: ChromeNotice,
}

fn deserialize_required_option<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

/// Why a request left the queue, so that every window can close it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Removal {
    Expired,
    Answered { approved: bool },
}

/// What became of an answer. Only `Recorded` decided anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Resolution {
    Recorded,
    AlreadyAllowed,
    AlreadyRefused,
    Expired,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub(crate) struct ResolvedRequest {
    pub request_id: u64,
    pub approved: bool,
}

/// When a request asked now will be denied if nobody answers it.
pub(crate) fn expiry() -> DateTime<Utc> {
    Utc::now() + APPROVAL_TIMEOUT
}

/// Decisions the frontend still owes us, keyed by request id.
#[derive(Default)]
pub struct PendingApprovals {
    entries: Mutex<HashMap<u64, PendingApproval>>,
    /// Permission requests nobody answered, until the owner dismisses them.
    timed_out: Mutex<Vec<ChromeRequest>>,
    /// Recent answers, for a window that is still showing the request.
    answered: Mutex<VecDeque<(u64, bool)>>,
}

struct PendingApproval {
    reply: PendingReply,
    request: ChromeRequest,
    publish_removed: Option<Box<dyn FnOnce(Removal) + Send>>,
}

/// A pending chrome request answers on exactly one of these channels: a single
/// yes/no prompt, or a whole-app install checklist.
enum PendingReply {
    Single(mpsc::Sender<bool>),
    Install(mpsc::Sender<InstallApprovalDecision>),
}

fn decision(approved: bool) -> ApprovalDecision {
    if approved {
        ApprovalDecision::Approved
    } else {
        ApprovalDecision::Denied
    }
}

impl PendingApprovals {
    pub fn resolve(&self, request_id: u64, approved: bool) -> Result<Resolution, String> {
        self.answer(request_id, approved, false, |reply| {
            if let PendingReply::Single(sender) = reply {
                // A dropped receiver means the kernel side already timed out
                // (and denied); the late answer is irrelevant.
                let _ = sender.send(approved);
            }
        })
    }

    /// Answer a batched install request. `grant_approvals` is positionally
    /// aligned with the prompt's grants; `event_approved` mirrors its optional
    /// event subscription.
    pub fn resolve_install(
        &self,
        request_id: u64,
        event_approved: Option<bool>,
        grant_approvals: Vec<bool>,
    ) -> Result<Resolution, String> {
        let approved = event_approved == Some(true) || grant_approvals.contains(&true);
        self.answer(request_id, approved, true, |reply| {
            if let PendingReply::Install(sender) = reply {
                let _ = sender.send(InstallApprovalDecision {
                    event_decision: event_approved.map(decision),
                    grant_decisions: grant_approvals.into_iter().map(decision).collect(),
                });
            }
        })
    }

    fn answer(
        &self,
        request_id: u64,
        approved: bool,
        install: bool,
        send: impl FnOnce(PendingReply),
    ) -> Result<Resolution, String> {
        let mut entries = self
            .entries
            .lock()
            .expect("pending approvals lock poisoned");
        let Some(mut pending) = entries.remove(&request_id) else {
            let answered = self.answered.lock().expect("answered lock poisoned");
            return Ok(match answered.iter().find(|(id, _)| *id == request_id) {
                Some((_, true)) => Resolution::AlreadyAllowed,
                Some((_, false)) => Resolution::AlreadyRefused,
                None => Resolution::Expired,
            });
        };
        // A wrong-channel answer must be a harmless error, never a destructive
        // drop of the pending sender.
        if matches!(pending.reply, PendingReply::Install(_)) != install {
            entries.insert(request_id, pending);
            return Err(if install {
                format!("chrome request '{request_id}' is not an install checklist")
            } else {
                format!("chrome request '{request_id}' is an install checklist")
            });
        }
        let publish_removed = pending.publish_removed.take();
        let mut answered = self.answered.lock().expect("answered lock poisoned");
        answered.push_back((request_id, approved));
        if answered.len() > MAX_REMEMBERED_ANSWERS {
            answered.pop_front();
        }
        drop(answered);
        drop(entries);
        send(pending.reply);
        if let Some(publish_removed) = publish_removed {
            publish_removed(Removal::Answered { approved });
        }
        Ok(Resolution::Recorded)
    }

    pub(crate) fn wait_for_decision(
        &self,
        request_id: u64,
        request: ChromeRequest,
        publish: impl FnOnce() -> bool,
        publish_removed: impl FnOnce(Removal) + Send + 'static,
    ) -> ApprovalDecision {
        let (sender, receiver) = mpsc::channel();
        self.entries
            .lock()
            .expect("pending approvals lock poisoned")
            .insert(
                request_id,
                PendingApproval {
                    reply: PendingReply::Single(sender),
                    request,
                    publish_removed: Some(Box::new(publish_removed)),
                },
            );
        if !publish() {
            self.remove(request_id);
            return ApprovalDecision::Denied;
        }
        match receiver.recv_timeout(APPROVAL_TIMEOUT) {
            Ok(approved) => decision(approved),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.expire(request_id);
                ApprovalDecision::Denied
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                self.remove(request_id);
                ApprovalDecision::Denied
            }
        }
    }

    pub(crate) fn wait_for_install_decision(
        &self,
        request_id: u64,
        request: ChromeRequest,
        denied: InstallApprovalDecision,
        publish: impl FnOnce() -> bool,
        publish_removed: impl FnOnce(Removal) + Send + 'static,
    ) -> InstallApprovalDecision {
        let (sender, receiver) = mpsc::channel();
        self.entries
            .lock()
            .expect("pending approvals lock poisoned")
            .insert(
                request_id,
                PendingApproval {
                    reply: PendingReply::Install(sender),
                    request,
                    publish_removed: Some(Box::new(publish_removed)),
                },
            );
        if !publish() {
            self.remove(request_id);
            return denied;
        }
        match receiver.recv_timeout(APPROVAL_TIMEOUT) {
            Ok(decision) => decision,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.expire(request_id);
                denied
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                self.remove(request_id);
                denied
            }
        }
    }

    fn remove(&self, request_id: u64) {
        self.entries
            .lock()
            .expect("pending approvals lock poisoned")
            .remove(&request_id);
    }

    fn expire(&self, request_id: u64) {
        let pending = self
            .entries
            .lock()
            .expect("pending approvals lock poisoned")
            .remove(&request_id);
        if let Some(mut pending) = pending {
            if matches!(
                pending.request,
                ChromeRequest::GrantIssuance { .. } | ChromeRequest::InstallApproval { .. }
            ) {
                let mut timed_out = self.timed_out.lock().expect("timed out lock poisoned");
                timed_out.push(pending.request.clone());
                let excess = timed_out.len().saturating_sub(MAX_TIMED_OUT);
                timed_out.drain(..excess);
            }
            if let Some(publish_removed) = pending.publish_removed.take() {
                publish_removed(Removal::Expired);
            }
        }
    }

    pub(crate) fn deny_app_id_prefix(&self, prefix: &str) {
        let pending = {
            let mut entries = self
                .entries
                .lock()
                .expect("pending approvals lock poisoned");
            let request_ids = entries
                .iter()
                .filter(|(_, pending)| pending.request.app_id().as_str().starts_with(prefix))
                .map(|(request_id, _)| *request_id)
                .collect::<Vec<_>>();
            request_ids
                .into_iter()
                .filter_map(|request_id| entries.remove(&request_id))
                .collect::<Vec<_>>()
        };
        for mut pending in pending {
            match (pending.reply, &pending.request) {
                (PendingReply::Single(sender), _) => {
                    let _ = sender.send(false);
                }
                (PendingReply::Install(sender), ChromeRequest::InstallApproval { prompt, .. }) => {
                    let _ = sender.send(InstallApprovalDecision {
                        event_decision: prompt.event.as_ref().map(|_| ApprovalDecision::Denied),
                        grant_decisions: vec![ApprovalDecision::Denied; prompt.grants.len()],
                    });
                }
                (PendingReply::Install(_), _) => {
                    unreachable!("install reply is paired with an install request")
                }
            }
            if let Some(publish_removed) = pending.publish_removed.take() {
                publish_removed(Removal::Expired);
            }
        }
    }

    pub(crate) fn timed_out(&self) -> Vec<ChromeRequest> {
        self.timed_out
            .lock()
            .expect("timed out lock poisoned")
            .clone()
    }

    pub(crate) fn dismiss_timed_out(&self, request_id: u64) {
        self.timed_out
            .lock()
            .expect("timed out lock poisoned")
            .retain(|request| request.request_id() != request_id);
    }

    pub(crate) fn request(&self, request_id: u64) -> Option<ChromeRequest> {
        self.entries
            .lock()
            .expect("pending approvals lock poisoned")
            .get(&request_id)
            .map(|entry| entry.request.clone())
    }

    /// The complete input of an action that still waits for an answer.
    pub(crate) fn input(&self, request_id: u64) -> Option<Arc<JsonObject>> {
        match self.request(request_id)? {
            ChromeRequest::CapabilityApproval { input, .. } => Some(input),
            _ => None,
        }
    }

    pub(crate) fn pending_requests(&self) -> Vec<ChromeRequest> {
        self.entries
            .lock()
            .expect("pending approvals lock poisoned")
            .values()
            .map(|entry| entry.request.clone())
            .collect()
    }
}

#[derive(Serialize, Clone)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub(crate) enum ChromeRequest {
    GrantIssuance {
        request_id: u64,
        expires_at: DateTime<Utc>,
        prompt: GrantIssuancePrompt,
    },
    CapabilityApproval {
        request_id: u64,
        expires_at: DateTime<Utc>,
        prompt: CapabilityApprovalPrompt,
        /// What the host knows about the input, stated next to it.
        facts: Box<ApprovalFacts>,
        /// The complete input, sent to the dialog only when the owner asks.
        #[serde(skip)]
        input: Arc<JsonObject>,
    },
    EventSubscription {
        request_id: u64,
        expires_at: DateTime<Utc>,
        prompt: EventSubscriptionPrompt,
    },
    /// One app's full install request, answered as a single checklist.
    InstallApproval {
        request_id: u64,
        expires_at: DateTime<Utc>,
        prompt: InstallApprovalPrompt,
    },
}

impl ChromeRequest {
    fn request_id(&self) -> u64 {
        match self {
            Self::GrantIssuance { request_id, .. }
            | Self::CapabilityApproval { request_id, .. }
            | Self::EventSubscription { request_id, .. }
            | Self::InstallApproval { request_id, .. } => *request_id,
        }
    }

    fn app_id(&self) -> &AppId {
        match self {
            Self::GrantIssuance { prompt, .. } => &prompt.app_id,
            Self::CapabilityApproval { prompt, .. } => &prompt.app_id,
            Self::EventSubscription { prompt, .. } => &prompt.app_id,
            Self::InstallApproval { prompt, .. } => &prompt.app_id,
        }
    }
}

/// How many capability approvals one app may have waiting at once.
///
/// Each `requires-approval` call raises its own modal, so an app calling in a
/// loop can bury the user in identical prompts. That is not just noise: a user
/// facing an unbroken stream of dialogs starts clicking the affirmative button
/// to clear them, which is precisely how deny-by-default stops meaning
/// anything. Past this many outstanding prompts the app's further calls are
/// refused outright, and the user is told once.
const MAX_PENDING_APPROVALS_PER_APP: usize = 3;

/// Per-app counter of capability approvals currently on screen or queued.
#[derive(Default)]
pub(crate) struct ApprovalSlots {
    outstanding: Mutex<HashMap<AppId, usize>>,
}

impl ApprovalSlots {
    /// Claim one of an app's slots, or refuse if it has none left.
    pub(crate) fn claim(&self, app_id: &AppId) -> bool {
        let mut outstanding = self
            .outstanding
            .lock()
            .expect("outstanding approvals lock poisoned");
        let count = outstanding.entry(app_id.clone()).or_insert(0);
        if *count >= MAX_PENDING_APPROVALS_PER_APP {
            return false;
        }
        *count += 1;
        true
    }

    pub(crate) fn release(&self, app_id: &AppId) {
        let mut outstanding = self
            .outstanding
            .lock()
            .expect("outstanding approvals lock poisoned");
        if let Some(count) = outstanding.get_mut(app_id) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                outstanding.remove(app_id);
            }
        }
    }
}

pub struct ShellChrome {
    app: AppHandle,
    pending: Arc<PendingApprovals>,
    notices: Arc<Mutex<TrustedNoticeStore>>,
    next_request_id: AtomicU64,
    approval_slots: ApprovalSlots,
    sources: Arc<ApprovalSources>,
}

impl ShellChrome {
    pub fn new(
        app: AppHandle,
        pending: Arc<PendingApprovals>,
        notices: Arc<Mutex<TrustedNoticeStore>>,
        sources: Arc<ApprovalSources>,
    ) -> Self {
        Self {
            sources,
            app,
            pending,
            notices,
            next_request_id: AtomicU64::new(0),
            approval_slots: ApprovalSlots::default(),
        }
    }

    fn ask(&self, request: ChromeRequest, request_id: u64) -> ApprovalDecision {
        let app = self.app.clone();
        self.pending.wait_for_decision(
            request_id,
            request.clone(),
            || self.app.emit(CHROME_REQUEST_EVENT, &request).is_ok(),
            move |removal| {
                let _ = match removal {
                    Removal::Expired => app.emit(CHROME_REQUEST_EXPIRED_EVENT, request_id),
                    Removal::Answered { approved } => app.emit(
                        CHROME_REQUEST_RESOLVED_EVENT,
                        ResolvedRequest {
                            request_id,
                            approved,
                        },
                    ),
                };
            },
        )
    }
}

impl TrustedChrome for ShellChrome {
    fn confirm_grant(&self, prompt: GrantIssuancePrompt) -> ApprovalDecision {
        let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        self.ask(
            ChromeRequest::GrantIssuance {
                request_id,
                expires_at: expiry(),
                prompt,
            },
            request_id,
        )
    }

    fn approve_capability(&self, mut prompt: CapabilityApprovalPrompt) -> ApprovalDecision {
        let input = std::mem::take(&mut prompt.input);
        let facts = self.sources.describe(&prompt.capability, &input);
        let app_id = prompt.app_id.clone();
        if !self.approval_slots.claim(&app_id) {
            // Denying is the safe direction and matches the port's contract
            // (an unanswered prompt is already a denial). The refusal is not
            // silent to the user: the kernel records `InvocationRefused`
            // against the run, which the ledger and the caller both surface.
            return ApprovalDecision::Denied;
        }
        let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        let decision = self.ask(
            ChromeRequest::CapabilityApproval {
                request_id,
                expires_at: expiry(),
                prompt,
                facts: Box::new(facts),
                input: Arc::new(input),
            },
            request_id,
        );
        self.approval_slots.release(&app_id);
        decision
    }

    fn show_notice(&self, notice: ChromeNotice) -> Result<(), ChromeNoticeError> {
        // Persist first, then publish the live toast. The kernel must see any
        // notice-store failure instead of continuing as though the notice were
        // durably recorded.
        let record = self
            .notices
            .lock()
            .expect("trusted notice store lock poisoned")
            .record(notice)
            .map_err(|error| ChromeNoticeError::Persistence {
                message: error.to_string(),
            })?;
        self.app
            .emit(CHROME_NOTICE_EVENT, &record)
            .map_err(|error| ChromeNoticeError::Delivery {
                message: error.to_string(),
            })
    }

    fn confirm_event_subscriptions(&self, prompt: EventSubscriptionPrompt) -> ApprovalDecision {
        let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        self.ask(
            ChromeRequest::EventSubscription {
                request_id,
                expires_at: expiry(),
                prompt,
            },
            request_id,
        )
    }

    fn confirm_install(&self, prompt: InstallApprovalPrompt) -> InstallApprovalDecision {
        // Nothing to decide (no grants, no event feed) — approve without a modal.
        if prompt.event.is_none() && prompt.grants.is_empty() {
            return InstallApprovalDecision {
                event_decision: None,
                grant_decisions: Vec::new(),
            };
        }
        let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        let denied = InstallApprovalDecision {
            event_decision: prompt.event.as_ref().map(|_| ApprovalDecision::Denied),
            grant_decisions: vec![ApprovalDecision::Denied; prompt.grants.len()],
        };
        let request = ChromeRequest::InstallApproval {
            request_id,
            expires_at: expiry(),
            prompt,
        };
        let app = self.app.clone();
        self.pending.wait_for_install_decision(
            request_id,
            request.clone(),
            denied,
            || self.app.emit(CHROME_REQUEST_EVENT, &request).is_ok(),
            move |removal| {
                let _ = match removal {
                    Removal::Expired => app.emit(CHROME_REQUEST_EXPIRED_EVENT, request_id),
                    Removal::Answered { approved } => app.emit(
                        CHROME_REQUEST_RESOLVED_EVENT,
                        ResolvedRequest {
                            request_id,
                            approved,
                        },
                    ),
                };
            },
        )
    }
}

#[cfg(test)]
mod tests;
