//! `OrchestrationMilestones.ts`: what the committed events say about a turn
//! that ended, a question or approval an agent waits on, a guest's request and
//! a watched pull request's news.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use async_trait::async_trait;
use serde::Serialize;
use talia_app::{Need, Want};
use talia_contracts::{
    OrchestrationV2Notification, OrchestrationV2NotificationSource,
    OrchestrationV2NotificationSourceMonitor,
};
use talia_kernel::{Cause, Env, EventFilter, Reactor, Reads};
use talia_model::{
    EventBody, Message, Run, RunStatus, RuntimeRequest, StoredEvent, Thread, ThreadId, Timestamp,
};
use talia_prims::DateTimeUtc;

use crate::event::{Actor, ActorKind, InputKind, Milestone, PullRequest, ThreadNews, ThreadRef};
use crate::hub::Hub;

pub struct ThreadMilestones {
    env: Need<Env>,
    reads: Want<dyn Reads>,
    hub: Arc<Hub>,
    /// A record updated again after a restart is not news unless its change is
    /// from after it.
    since: OnceLock<Timestamp>,
    /// Each thread's waiting guest messages, with their link, so that a
    /// resolution is told once and a closed link is seen.
    guests: Mutex<HashMap<ThreadId, Vec<(String, String)>>>,
}

/// The word a contract's value is written as.
fn word(value: &impl Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(word)) => word,
        _ => String::new(),
    }
}

fn settled(status: RunStatus) -> Option<&'static str> {
    match status {
        RunStatus::Completed => Some("completed"),
        RunStatus::Failed => Some("failed"),
        RunStatus::Interrupted => Some("interrupted"),
        RunStatus::Cancelled => Some("cancelled"),
        _ => None,
    }
}

fn input_kind(kind: &str) -> Option<InputKind> {
    match kind {
        "user_input" | "mcp-elicitation" => Some(InputKind::UserInput),
        "command" | "file-read" | "file-change" | "permission" => Some(InputKind::Approval),
        _ => None,
    }
}

fn thread_ref(thread: &Thread) -> ThreadRef {
    let lineage = &thread.lineage;
    ThreadRef {
        project_id: word(&thread.project_id),
        thread_id: word(&thread.id),
        parent_thread_id: lineage.parent_thread_id.as_ref().map(word),
        subagent: lineage
            .relationship_to_parent
            .as_ref()
            .is_some_and(|relationship| word(relationship) == "subagent"),
        workflow_run_id: thread
            .workflow_run
            .as_ref()
            .and_then(Option::as_ref)
            .map(|origin| word(&origin.run_id)),
    }
}

impl ThreadMilestones {
    pub fn new(env: Need<Env>, reads: Want<dyn Reads>, hub: Arc<Hub>) -> Self {
        Self {
            env,
            reads,
            hub,
            since: OnceLock::new(),
            guests: Mutex::default(),
        }
    }

    /// What is older than this is no news. Set once, by whoever asks first.
    pub fn since(&self) -> Timestamp {
        *self
            .since
            .get_or_init(|| DateTimeUtc::now(self.env.get().clock.as_ref()).into())
    }

    async fn thread(&self, thread_id: &ThreadId) -> Result<Option<ThreadRef>, Cause> {
        let Some(reads) = self.reads.get() else {
            return Ok(None);
        };
        let found = reads.find_thread(thread_id).await;
        let found = found.map_err(talia_kernel::cause)?;
        Ok(found.as_ref().map(thread_ref))
    }

    async fn run_updated(&self, run: &Run, thread_id: &ThreadId) -> Result<(), Cause> {
        // A queued run cancelled before it started did no work worth telling of.
        let (Some(_), Some(completed)) = (&run.started_at, run.completed_at) else {
            return Ok(());
        };
        let Some(outcome) = settled(run.status) else {
            return Ok(());
        };
        if completed < self.since() {
            return Ok(());
        }
        let Some(thread) = self.thread(thread_id).await? else {
            return Ok(());
        };
        let actor = Actor {
            id: Some(word(&run.provider_instance_id)),
            ..Actor::of(ActorKind::Agent)
        };
        let run_id = word(&run.id);
        self.hub.publish(Milestone::thread(
            &run_id,
            completed.to_string(),
            actor,
            thread,
            ThreadNews::RunSettled {
                run_id: run_id.clone(),
                outcome,
            },
        ));
        Ok(())
    }

    async fn request_updated(
        &self,
        request: &RuntimeRequest,
        thread_id: &ThreadId,
        occurred_at: Timestamp,
    ) -> Result<(), Cause> {
        let Some(kind) = input_kind(&word(&request.kind)) else {
            return Ok(());
        };
        let status = word(&request.status);
        let resolution = match status.as_str() {
            "pending" => None,
            "resolved" => Some(("resolved", ActorKind::User)),
            "expired" => Some(("expired", ActorKind::System)),
            "cancelled" => Some(("cancelled", ActorKind::System)),
            _ => return Ok(()),
        };
        let at = match resolution {
            None => request.created_at,
            Some(_) => request.resolved_at.unwrap_or(occurred_at),
        };
        if at < self.since() {
            return Ok(());
        }
        let Some(thread) = self.thread(thread_id).await? else {
            return Ok(());
        };
        let request_id = word(&request.id);
        let key = request_id.clone();
        let (actor, news) = match resolution {
            None => (
                ActorKind::Agent,
                ThreadNews::NeedsInput { request_id, kind },
            ),
            Some((resolution, actor)) => (
                actor,
                ThreadNews::InputResolved {
                    request_id,
                    kind,
                    resolution,
                },
            ),
        };
        let actor = Actor::of(actor);
        self.hub
            .publish(Milestone::thread(&key, at.to_string(), actor, thread, news));
        Ok(())
    }
}

impl ThreadMilestones {
    /// What a thread's guest link holds now, against what was waiting on it.
    /// `ended`: the thread was archived or deleted, which closes the link.
    fn guest_share(&self, thread: &Thread, ended: bool, occurred_at: Timestamp) {
        let share = thread
            .guest_share
            .as_ref()
            .and_then(Option::as_ref)
            .filter(|_| !ended);
        let about = thread_ref(thread);
        let mut guests = self.guests.lock().unwrap_or_else(PoisonError::into_inner);
        let before = guests.remove(&thread.id).unwrap_or_default();
        let waited = |id: &str| before.iter().any(|(message, _)| message == id);
        let tell = |key: &str, actor: Actor, news: ThreadNews| {
            let at = occurred_at.to_string();
            let thread = about.clone();
            self.hub
                .publish(Milestone::thread(key, at, actor, thread, news));
        };
        let resolved = |share_id: String, message: &str, resolution: &'static str| {
            let news = ThreadNews::GuestRequestResolved {
                share_id,
                guest_message_id: message.to_owned(),
                resolution,
            };
            tell(message, Actor::of(ActorKind::User), news);
        };
        let mut pending = Vec::new();
        let messages = share.map(|share| share.messages.as_slice());
        for message in messages.unwrap_or_default() {
            let Some(share) = share else { break };
            let (share_id, id) = (word(&share.id), word(&message.id));
            let status = message.status.as_str();
            if status != "pending" {
                if waited(&id) {
                    resolved(share_id, &id, status);
                }
                continue;
            }
            pending.push((id.clone(), share_id.clone()));
            let submitted = DateTimeUtc::parse(&message.submitted_at).map(Timestamp::from);
            if waited(&id) || submitted.is_none_or(|at| at < self.since()) {
                continue;
            }
            let actor = Actor {
                kind: ActorKind::Guest,
                id: Some(share_id.clone()),
                label: share.guest_name.as_ref().map(word),
            };
            let news = ThreadNews::GuestRequest {
                share_id,
                guest_message_id: id.clone(),
            };
            tell(&id, actor, news);
        }
        // Gone from the link without an answer: it was closed or replaced.
        for (id, share_id) in &before {
            let there = messages.is_some_and(|all| all.iter().any(|it| word(&it.id) == *id));
            if !there {
                resolved(share_id.clone(), id, "closed");
            }
        }
        if !pending.is_empty() {
            guests.insert(thread.id.clone(), pending);
        }
    }

    /// The message a watch woke its thread with.
    async fn message_updated(&self, message: &Message, thread_id: &ThreadId) -> Result<(), Cause> {
        let Some((notification, monitor)) = watch_wake(message) else {
            return Ok(());
        };
        if message.created_at < self.since() {
            return Ok(());
        }
        let Some(thread) = self.thread(thread_id).await? else {
            return Ok(());
        };
        let first = monitor.pull_request.iter().flatten();
        let others = monitor.other_pull_requests.iter().flatten().flatten();
        let stamps: Vec<_> = first.chain(others).collect();
        let news = ThreadNews::PrWatchWake {
            pull_requests: stamps
                .iter()
                .map(|stamp| PullRequest {
                    host: word(&stamp.host),
                    repository: word(&stamp.repository),
                    number: stamp.number,
                })
                .collect(),
            outcome: word(&notification.outcome),
            summary: word(&notification.summary),
            watch_ended: stamps
                .iter()
                .any(|stamp| stamp.watch_ended.flatten() == Some(true)),
        };
        let actor = Actor {
            label: Some("pull request watch".to_owned()),
            ..Actor::of(ActorKind::System)
        };
        let key = word(&message.id);
        let at = message.created_at.to_string();
        self.hub
            .publish(Milestone::thread(&key, at, actor, thread, news));
        Ok(())
    }
}

/// The news of a watched pull request, when `message` is one.
fn watch_wake(
    message: &Message,
) -> Option<(
    &OrchestrationV2Notification,
    &OrchestrationV2NotificationSourceMonitor,
)> {
    let notification = message.notification.as_ref()?.as_ref()?;
    let OrchestrationV2NotificationSource::Monitor(monitor) = &notification.source else {
        return None;
    };
    monitor.pull_request.as_ref()?.as_ref()?;
    Some((notification, monitor))
}

#[async_trait]
impl Reactor for ThreadMilestones {
    fn name(&self) -> &'static str {
        "milestones"
    }

    fn filter(&self) -> EventFilter {
        // A watch's news arrives as a message.
        EventFilter::All
    }

    fn wants(&self, event: &StoredEvent) -> bool {
        match &event.event.body {
            EventBody::RunUpdated(run) => run.completed_at.is_some(),
            EventBody::RuntimeRequestUpdated(_)
            | EventBody::ThreadGuestShareUpdated(_)
            | EventBody::ThreadArchived(_)
            | EventBody::ThreadDeleted(_) => true,
            EventBody::MessageUpdated(message) => watch_wake(message).is_some(),
            _ => false,
        }
    }

    async fn handle(&self, event: &StoredEvent) -> Result<(), Cause> {
        let thread_id = &event.event.thread_id;
        match &event.event.body {
            EventBody::RunUpdated(run) => self.run_updated(run, thread_id).await,
            EventBody::RuntimeRequestUpdated(request) => {
                self.request_updated(request, thread_id, event.event.occurred_at)
                    .await
            }
            EventBody::ThreadGuestShareUpdated(thread) => {
                self.guest_share(thread, false, event.event.occurred_at);
                Ok(())
            }
            EventBody::ThreadArchived(thread) | EventBody::ThreadDeleted(thread) => {
                self.guest_share(thread, true, event.event.occurred_at);
                Ok(())
            }
            EventBody::MessageUpdated(message) => self.message_updated(message, thread_id).await,
            _ => Ok(()),
        }
    }
}
