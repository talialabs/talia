//! `MilestoneEvent` of `packages/contracts/src/milestones.ts`. A milestone
//! carries ids, names and outcomes: of what was said in a thread, nothing.

use serde::ser::{Serialize, SerializeMap as _, Serializer};

/// Who caused it, as far as the server knows.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Actor {
    #[serde(rename = "type")]
    pub kind: ActorKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ActorKind {
    User,
    Agent,
    System,
    Guest,
}

impl Actor {
    pub const fn of(kind: ActorKind) -> Self {
        Self {
            kind,
            id: None,
            label: None,
        }
    }
}

/// `approval` covers command, file and permission prompts; `user_input`
/// covers questions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InputKind {
    UserInput,
    Approval,
}

/// Which workflow run a workflow milestone is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkflowRun {
    pub run_id: String,
    pub workflow: String,
    pub title: String,
    /// The run that invoked this one, when one did.
    pub parent_run_id: Option<String>,
}

/// What a workflow milestone says beyond its run. The outcomes and resolutions
/// are upstream's words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkflowNews {
    Started,
    NeedsInput {
        step: String,
        question: String,
    },
    InputResolved {
        step: String,
        resolution: &'static str,
    },
    Paused {
        reason: String,
    },
    Resumed,
    Ended {
        outcome: String,
        detail: Option<String>,
    },
}

/// What happened to a thread. Its outcomes and resolutions are upstream's
/// words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThreadNews {
    RunSettled {
        run_id: String,
        outcome: &'static str,
    },
    NeedsInput {
        request_id: String,
        kind: InputKind,
    },
    InputResolved {
        request_id: String,
        kind: InputKind,
        resolution: &'static str,
    },
    /// A guest on a shared thread asked for something.
    GuestRequest {
        share_id: String,
        guest_message_id: String,
    },
    /// `closed` when the link was closed or replaced with the request still
    /// waiting.
    GuestRequestResolved {
        share_id: String,
        guest_message_id: String,
        resolution: &'static str,
    },
    /// A watched pull request changed and woke its thread.
    PrWatchWake {
        pull_requests: Vec<PullRequest>,
        outcome: String,
        summary: String,
        /// The watch ended with this wake.
        watch_ended: bool,
    },
}

/// `ThreadPullRequestKey`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct PullRequest {
    pub host: String,
    pub repository: String,
    pub number: u64,
}

/// The thread a thread milestone is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadRef {
    pub project_id: String,
    pub thread_id: String,
    pub parent_thread_id: Option<String>,
    /// A subagent's thread.
    pub subagent: bool,
    /// The workflow run whose agent step it is.
    pub workflow_run_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Subject {
    Thread(ThreadRef, ThreadNews),
    Workflow(WorkflowRun, WorkflowNews),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Milestone {
    /// Stable for one transition, so publishing it twice is one milestone.
    pub id: String,
    /// ISO 8601.
    pub occurred_at: String,
    pub actor: Actor,
    pub subject: Subject,
}

impl Milestone {
    /// A thread's milestone: its id is its type and `key`.
    pub fn thread(
        key: &str,
        occurred_at: String,
        actor: Actor,
        thread: ThreadRef,
        news: ThreadNews,
    ) -> Self {
        Self::new(key, occurred_at, actor, Subject::Thread(thread, news))
    }

    /// A workflow run's milestone; the server is who caused it.
    pub fn workflow(key: &str, occurred_at: String, run: WorkflowRun, news: WorkflowNews) -> Self {
        let actor = Actor::of(ActorKind::System);
        Self::new(key, occurred_at, actor, Subject::Workflow(run, news))
    }

    fn new(key: &str, occurred_at: String, actor: Actor, subject: Subject) -> Self {
        let mut made = Self {
            id: String::new(),
            occurred_at,
            actor,
            subject,
        };
        made.id = format!("{}:{key}", made.kind());
        made
    }

    /// The `type`.
    pub fn kind(&self) -> &'static str {
        match &self.subject {
            Subject::Thread(_, news) => match news {
                ThreadNews::RunSettled { .. } => "thread.run_settled",
                ThreadNews::NeedsInput { .. } => "thread.needs_input",
                ThreadNews::InputResolved { .. } => "thread.input_resolved",
                ThreadNews::GuestRequest { .. } => "thread.guest_request",
                ThreadNews::GuestRequestResolved { .. } => "thread.guest_request_resolved",
                ThreadNews::PrWatchWake { .. } => "pr.watch_wake",
            },
            Subject::Workflow(_, news) => match news {
                WorkflowNews::Started => "workflow.run_started",
                WorkflowNews::NeedsInput { .. } => "workflow.needs_input",
                WorkflowNews::InputResolved { .. } => "workflow.input_resolved",
                WorkflowNews::Paused { .. } => "workflow.run_paused",
                WorkflowNews::Resumed => "workflow.run_resumed",
                WorkflowNews::Ended { .. } => "workflow.run_ended",
            },
        }
    }

    pub fn project_id(&self) -> Option<&str> {
        match &self.subject {
            Subject::Thread(thread, _) => Some(&thread.project_id),
            Subject::Workflow(..) => None,
        }
    }

    pub fn thread_id(&self) -> Option<&str> {
        match &self.subject {
            Subject::Thread(thread, _) => Some(&thread.thread_id),
            Subject::Workflow(..) => None,
        }
    }

    /// The workflow's name, for a workflow milestone.
    pub fn workflow_name(&self) -> Option<&str> {
        match &self.subject {
            Subject::Thread(..) => None,
            Subject::Workflow(run, _) => Some(&run.workflow),
        }
    }

    pub fn workflow_run_id(&self) -> Option<&str> {
        match &self.subject {
            Subject::Thread(thread, _) => thread.workflow_run_id.as_deref(),
            Subject::Workflow(run, _) => Some(&run.run_id),
        }
    }

    /// A subagent's thread, or a run another run invoked. Muted unless asked
    /// for.
    pub fn is_subagent_child(&self) -> bool {
        match &self.subject {
            Subject::Thread(thread, _) => thread.subagent,
            Subject::Workflow(run, _) => run.parent_run_id.is_some(),
        }
    }
}

/// Keys in the order of upstream's schema.
impl Serialize for Milestone {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("id", &self.id)?;
        map.serialize_entry("occurredAt", &self.occurred_at)?;
        map.serialize_entry("projectId", &self.project_id())?;
        map.serialize_entry("threadId", &self.thread_id())?;
        let parent = match &self.subject {
            Subject::Thread(thread, _) => thread.parent_thread_id.as_deref(),
            Subject::Workflow(..) => None,
        };
        map.serialize_entry("parentThreadId", &parent)?;
        map.serialize_entry("actor", &self.actor)?;
        map.serialize_entry("isSubagentChild", &self.is_subagent_child())?;
        if let Some(id) = self.workflow_run_id() {
            map.serialize_entry("workflowRunId", id)?;
        }
        if let Subject::Workflow(run, _) = &self.subject {
            map.serialize_entry("workflow", &run.workflow)?;
            map.serialize_entry("runTitle", &run.title)?;
            map.serialize_entry("parentWorkflowRunId", &run.parent_run_id)?;
        }
        map.serialize_entry("type", self.kind())?;
        match &self.subject {
            Subject::Thread(_, news) => match news {
                ThreadNews::RunSettled { run_id, outcome } => {
                    map.serialize_entry("runId", run_id)?;
                    map.serialize_entry("outcome", outcome)?;
                }
                ThreadNews::NeedsInput { request_id, kind } => {
                    map.serialize_entry("requestId", request_id)?;
                    map.serialize_entry("kind", kind)?;
                }
                ThreadNews::InputResolved {
                    request_id,
                    kind,
                    resolution,
                } => {
                    map.serialize_entry("requestId", request_id)?;
                    map.serialize_entry("kind", kind)?;
                    map.serialize_entry("resolution", resolution)?;
                }
                ThreadNews::GuestRequest {
                    share_id,
                    guest_message_id,
                } => {
                    map.serialize_entry("shareId", share_id)?;
                    map.serialize_entry("guestMessageId", guest_message_id)?;
                }
                ThreadNews::GuestRequestResolved {
                    share_id,
                    guest_message_id,
                    resolution,
                } => {
                    map.serialize_entry("shareId", share_id)?;
                    map.serialize_entry("guestMessageId", guest_message_id)?;
                    map.serialize_entry("resolution", resolution)?;
                }
                ThreadNews::PrWatchWake {
                    pull_requests,
                    outcome,
                    summary,
                    watch_ended,
                } => {
                    map.serialize_entry("pullRequests", pull_requests)?;
                    map.serialize_entry("outcome", outcome)?;
                    map.serialize_entry("summary", summary)?;
                    map.serialize_entry("watchEnded", watch_ended)?;
                }
            },
            Subject::Workflow(_, news) => match news {
                WorkflowNews::Started | WorkflowNews::Resumed => {}
                WorkflowNews::NeedsInput { step, question } => {
                    map.serialize_entry("step", step)?;
                    map.serialize_entry("question", question)?;
                }
                WorkflowNews::InputResolved { step, resolution } => {
                    map.serialize_entry("step", step)?;
                    map.serialize_entry("resolution", resolution)?;
                }
                WorkflowNews::Paused { reason } => map.serialize_entry("reason", reason)?,
                WorkflowNews::Ended { outcome, detail } => {
                    map.serialize_entry("outcome", outcome)?;
                    map.serialize_entry("detail", detail)?;
                }
            },
        }
        map.end()
    }
}
