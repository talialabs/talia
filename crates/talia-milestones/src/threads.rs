//! `OrchestrationMilestones.ts`: what the committed events say about a turn
//! that ended and about a question or approval an agent waits on.

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use serde::Serialize;
use talia_app::{Need, Want};
use talia_kernel::{Cause, Env, EventFilter, Reactor, Reads};
use talia_model::{
    EventBody, Run, RunStatus, RuntimeRequest, StoredEvent, Thread, ThreadId, Timestamp,
};
use talia_prims::DateTimeUtc;

use crate::event::{Actor, ActorKind, InputKind, Milestone, ThreadNews, ThreadRef};
use crate::hub::Hub;

pub struct ThreadMilestones {
    env: Need<Env>,
    reads: Want<dyn Reads>,
    hub: Arc<Hub>,
    /// A record updated again after a restart is not news unless its change is
    /// from after it.
    since: OnceLock<Timestamp>,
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

#[async_trait]
impl Reactor for ThreadMilestones {
    fn name(&self) -> &'static str {
        "milestones"
    }

    fn filter(&self) -> EventFilter {
        EventFilter::Lifecycle
    }

    fn wants(&self, event: &StoredEvent) -> bool {
        match &event.event.body {
            EventBody::RunUpdated(run) => run.completed_at.is_some(),
            EventBody::RuntimeRequestUpdated(_) => true,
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
            _ => Ok(()),
        }
    }
}
