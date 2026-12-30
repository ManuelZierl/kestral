//! Tells the owner how a routine went through apps that can send notifications.
//!
//! A notice is stored with its routine before anything is sent, so a restart or
//! an unreachable service only delays it. The app answers what the service said;
//! nobody learns here whether a person saw it. A notice names a Run and never
//! carries its input or result, and it cannot answer an approval.
use std::collections::BTreeSet;
use std::sync::Arc;

use app_host_kernel::ids::CapabilityName;
use app_host_kernel::primitives::grant::{GrantCondition, GrantStatus};
use serde_json::json;

use super::*;
use crate::owner_calls::OwnerCall;

pub(crate) const PREFIX: &str = "notification.";
const SEND: &str = "notification.send";
const PUSH_STATUS: &str = "notification.push-status";
const PUSH_ADD: &str = "notification.push-add";
const PUSH_REMOVE: &str = "notification.push-remove";

const KEPT: usize = 100;
const MAX_PER_HOUR: usize = 20;
/// An attempt that has not answered by then was interrupted by a restart.
const LEASE_SECONDS: i64 = 120;
const FIRST_RETRY_SECONDS: i64 = 30;

/// Sends for every routine. It holds no other permission, and routines never
/// react to its Runs, so a notification cannot cause the next one.
pub(crate) fn holder() -> AppId {
    AppId::new("routines.notices")
}

pub(crate) fn manifest() -> AppManifest {
    AppManifest {
        app_id: holder(),
        display_name: "Routine notifications".into(),
        description: "Tells you how routines went, through an app you choose.".into(),
        event_subscriptions: vec![],
        ..super::manifest(Some("notices"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum NoticeEvent {
    Completed,
    Failed,
    ApprovalNeeded,
}

impl NoticeEvent {
    fn text(self) -> &'static str {
        match self {
            Self::Completed => "A routine finished.",
            Self::Failed => "A routine did not finish.",
            Self::ApprovalNeeded => "A routine needs your approval.",
        }
    }
}

/// What the owner wants to hear about one routine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Notify {
    pub events: BTreeSet<NoticeEvent>,
    /// The routine's name then passes through the notification service.
    pub show_name: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Notice {
    /// The same for every attempt, so that a receiver can drop a repetition.
    id: String,
    event: NoticeEvent,
    run_id: Option<RunId>,
    /// The app that sends it, or `None` when there was none.
    app: Option<AppId>,
    at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    state: NoticeState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
enum NoticeState {
    Waiting {
        next_at: DateTime<Utc>,
        attempts: u32,
        problem: Option<String>,
    },
    /// The service took it. That is not proof that a device showed it.
    Accepted {
        at: DateTime<Utc>,
        detail: String,
    },
    NotSent {
        reason: String,
    },
}

impl Routine {
    /// Queue what the owner asked to hear about, once for each app.
    pub(super) fn announce(
        &mut self,
        event: NoticeEvent,
        run_id: Option<&RunId>,
        expires_at: Option<DateTime<Utc>>,
        apps: &[AppId],
    ) {
        let wanted = |notify: &Notify| notify.events.contains(&event);
        if !self.spec.notify.as_ref().is_some_and(wanted) {
            return;
        }
        let id = match run_id {
            Some(run_id) => format!("{}:{run_id}", event_name(event)),
            None => format!("{}:{}", event_name(event), uuid::Uuid::new_v4()),
        };
        if self.notices.iter().any(|notice| notice.id == id) {
            return;
        }
        let now = Utc::now();
        let hour_ago = now - chrono::Duration::hours(1);
        let recent: BTreeSet<_> = self
            .notices
            .iter()
            .filter(|notice| notice.at > hour_ago)
            .map(|notice| &notice.id)
            .collect();
        if recent.len() >= MAX_PER_HOUR {
            return;
        }
        let refused = if apps.is_empty() {
            Some("No app may send notifications.".to_string())
        } else if recent.len() + 1 == MAX_PER_HOUR {
            Some(format!(
                "More than {MAX_PER_HOUR} notifications in an hour. The next ones are left out."
            ))
        } else {
            None
        };
        let apps: Vec<_> = match refused {
            Some(_) => vec![None],
            None => apps.iter().cloned().map(Some).collect(),
        };
        for app in apps {
            let state = match &refused {
                Some(reason) => NoticeState::NotSent {
                    reason: reason.clone(),
                },
                None => NoticeState::Waiting {
                    next_at: now,
                    attempts: 0,
                    problem: None,
                },
            };
            self.notices.insert(
                0,
                Notice {
                    id: id.clone(),
                    event,
                    run_id: run_id.cloned(),
                    app,
                    at: now,
                    expires_at: expires_at.unwrap_or(now + chrono::Duration::days(1)),
                    state,
                },
            );
        }
        self.notices.truncate(KEPT);
    }

    fn notice(&mut self, id: &str, app: &AppId) -> Option<&mut Notice> {
        self.notices
            .iter_mut()
            .find(|notice| notice.id == id && notice.app.as_ref() == Some(app))
    }
}

fn event_name(event: NoticeEvent) -> String {
    json!(event).as_str().unwrap_or_default().to_owned()
}

#[derive(Debug, Serialize)]
pub(crate) struct NoticeChannel {
    app_id: AppId,
    name: String,
    /// Whether routines may use it without asking each time.
    allowed: bool,
    /// Whether it can notify browsers.
    push: bool,
}

fn channels_in(kernel: &Kernel) -> Vec<NoticeChannel> {
    let grants = kernel.grant_statuses_for(&holder());
    kernel
        .installed_apps()
        .filter_map(|app| {
            let has = |name: &str| {
                app.manifest
                    .capabilities
                    .iter()
                    .any(|capability| capability.name.as_str() == name)
            };
            let send = CapabilityRef {
                provider: app.manifest.app_id.clone(),
                capability: CapabilityName::new(SEND),
            };
            has(SEND).then(|| NoticeChannel {
                app_id: app.manifest.app_id.clone(),
                name: app.manifest.display_name.clone(),
                // Nobody is there to answer a question about a notification.
                allowed: grants.iter().any(|status| {
                    status.status == GrantStatus::Active
                        && status.grant.condition != GrantCondition::RequiresApproval
                        && status.grant.scope.covers(&send)
                }),
                push: has(PUSH_STATUS) && has(PUSH_ADD) && has(PUSH_REMOVE),
            })
        })
        .collect()
}

pub(crate) fn channels(host: &RoutineHost) -> Result<Vec<NoticeChannel>, String> {
    Ok(channels_in(&*kernel(host)?))
}

/// The apps a new notice goes to.
pub(super) fn apps(kernel: &Kernel) -> Vec<AppId> {
    channels_in(kernel)
        .into_iter()
        .filter(|channel| channel.allowed)
        .map(|channel| channel.app_id)
        .collect()
}

const fn call(capability: &'static str, goal: &'static str) -> OwnerCall {
    OwnerCall {
        capability,
        reason: "Routine notifications",
        goal,
        busy: "Too many notifications are being sent at once",
        refused: "Routine notifications may not use this app",
        timeout: Duration::from_secs(30),
    }
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
enum Answer {
    Accepted { detail: String },
    NotSent { reason: String },
}

/// The input of `notification.send`.
#[derive(Serialize)]
struct Message<'a> {
    id: &'a str,
    event: &'a str,
    title: &'a str,
    body: &'a str,
    link: &'a str,
    expires_at: DateTime<Utc>,
}

fn send(host: &RoutineHost, app: &AppId, message: Message) -> Result<Answer, String> {
    let answer = host.notice_calls.run(
        &call(SEND, "Send a notification"),
        app.clone(),
        uuid::Uuid::new_v4().to_string(),
        json!(message),
    )?;
    serde_json::from_value(answer)
        .map_err(|_| "The app answered in a form Kestral does not know".into())
}

/// Send what is due. Sending takes a while and must not hold up routines.
pub(super) fn dispatch(host: &Arc<RoutineHost>) -> Result<(), String> {
    for (routine, id, app) in claim(host, Utc::now())? {
        let host = host.clone();
        tauri::async_runtime::spawn_blocking(move || {
            if let Err(error) = attempt(&host, &routine, &id, &app) {
                eprintln!("A notification of routine {routine} failed: {error}");
            }
        });
    }
    Ok(())
}

pub(super) fn claim(
    host: &RoutineHost,
    now: DateTime<Utc>,
) -> Result<Vec<(String, String, AppId)>, String> {
    let mut state = store(host)?;
    let due: Vec<_> = state
        .all()
        .iter()
        .flat_map(|routine| {
            routine.notices.iter().filter_map(|notice| {
                let NoticeState::Waiting { next_at, .. } = notice.state else {
                    return None;
                };
                (next_at <= now)
                    .then(|| Some((routine.id.clone(), notice.id.clone(), notice.app.clone()?)))?
            })
        })
        .collect();
    for (routine, id, app) in &due {
        state.update(routine, |r| {
            if let Some(notice) = r.notice(id, app) {
                if let NoticeState::Waiting { next_at, .. } = &mut notice.state {
                    *next_at = now + chrono::Duration::seconds(LEASE_SECONDS);
                }
            }
            Ok(())
        })?;
    }
    Ok(due)
}

pub(super) fn attempt(
    host: &RoutineHost,
    routine: &str,
    id: &str,
    app: &AppId,
) -> Result<(), String> {
    let (notice, title) = {
        let mut state = store(host)?.get(routine)?.clone();
        let title = match &state.spec.notify {
            Some(notify) if notify.show_name => state.spec.name.clone(),
            _ => "Kestral".into(),
        };
        match state.notice(id, app) {
            Some(notice) => (notice.clone(), title),
            None => return Ok(()),
        }
    };
    let NoticeState::Waiting {
        attempts, problem, ..
    } = notice.state
    else {
        return Ok(());
    };
    let now = Utc::now();
    let answered = notice.event == NoticeEvent::ApprovalNeeded
        && !kernel(host)?
            .waiting_approvals()
            .iter()
            .any(|waiting| Some(&waiting.prompt.run_id) == notice.run_id.as_ref());
    let next = if answered {
        NoticeState::NotSent {
            reason: "The request was answered before.".into(),
        }
    } else if notice.expires_at <= now {
        NoticeState::NotSent {
            reason: format!(
                "Given up: {}",
                problem.unwrap_or_else(|| "it was too late".into())
            ),
        }
    } else {
        let link = match &notice.run_id {
            Some(run_id) => format!("#/run/{run_id}"),
            None => "#/apps/routines".into(),
        };
        let answer = send(
            host,
            app,
            Message {
                id,
                event: &event_name(notice.event),
                title: &title,
                body: notice.event.text(),
                link: &link,
                expires_at: notice.expires_at,
            },
        );
        match answer {
            Ok(Answer::Accepted { detail }) => NoticeState::Accepted {
                at: Utc::now(),
                detail: clipped(&detail),
            },
            Ok(Answer::NotSent { reason }) => NoticeState::NotSent {
                reason: clipped(&reason),
            },
            Err(problem) => {
                let delay = FIRST_RETRY_SECONDS.saturating_mul(4_i64.pow(attempts.min(6)));
                NoticeState::Waiting {
                    // The last attempt is when it expires, to record the end.
                    next_at: (Utc::now() + chrono::Duration::seconds(delay)).min(notice.expires_at),
                    attempts: attempts + 1,
                    problem: Some(clipped(&problem)),
                }
            }
        }
    };
    store(host)?.update(routine, |r| {
        if let Some(notice) = r.notice(id, app) {
            notice.state = next;
        }
        Ok(())
    })
}

/// Send one now, so that the owner can see whether it arrives.
pub(crate) fn test(host: &RoutineHost, app: AppId) -> Result<String, String> {
    let answer = send(
        host,
        &app,
        Message {
            id: &format!("test:{}", uuid::Uuid::new_v4()),
            event: "test",
            title: "Kestral",
            body: "Notifications of your routines arrive here.",
            link: "#/apps/routines",
            expires_at: Utc::now() + chrono::Duration::minutes(10),
        },
    )?;
    match answer {
        Answer::Accepted { detail } => Ok(detail),
        Answer::NotSent { reason } => Err(reason),
    }
}

/// What a browser needs to subscribe, and the browsers that did.
#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct PushStatus {
    public_key: String,
    devices: Vec<PushDevice>,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct PushDevice {
    /// SHA-256 of the subscription's address, so a browser finds itself.
    id: String,
    name: String,
    added_at: DateTime<Utc>,
}

/// The address and keys a browser made for this app. Whoever has them can
/// send to that browser, so only the app stores them.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PushSubscription {
    endpoint: String,
    p256dh: String,
    auth: String,
}

fn push(
    host: &RoutineHost,
    app: AppId,
    capability: &'static str,
    goal: &'static str,
    input: serde_json::Value,
) -> Result<PushStatus, String> {
    let answer = host.notice_calls.run(
        &call(capability, goal),
        app,
        uuid::Uuid::new_v4().to_string(),
        input,
    )?;
    serde_json::from_value(answer)
        .map_err(|_| "The app answered in a form Kestral does not know".into())
}

pub(crate) fn push_status(host: &RoutineHost, app: AppId) -> Result<PushStatus, String> {
    push(host, app, PUSH_STATUS, "List notified browsers", json!({}))
}

pub(crate) fn add_push(
    host: &RoutineHost,
    app: AppId,
    name: String,
    subscription: PushSubscription,
) -> Result<PushStatus, String> {
    let input = json!({"name": name, "subscription": subscription});
    push(host, app, PUSH_ADD, "Notify a browser", input)
}

pub(crate) fn remove_push(
    host: &RoutineHost,
    app: AppId,
    id: String,
) -> Result<PushStatus, String> {
    let input = json!({"id": id});
    push(host, app, PUSH_REMOVE, "Stop notifying a browser", input)
}

#[cfg(test)]
mod tests;
