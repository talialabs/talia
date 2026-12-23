//! Following one task until it is done here and nothing of it is left to stop
//! there (`follow`, `followOnce`, `followOne`).

use std::collections::HashMap;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_util::{FutureExt as _, StreamExt as _};
use serde_json::{Value, json};
use talia_kernel::{AgentToolFailure, RecordFilter, RemoteResult, Subscription};
use talia_model::*;
use talia_prims::SystemRandom;
use talia_prims::schedule::Schedule;

use super::questions::{Told, queued_questions};
use super::reply::Wanted;
use super::terminal_status;
use super::{Ended, Failed, Parent, RemoteChild, Tasks, encoded, here, present, stop_count};

/// How long one wait on a thread there lasts at most before it is looked at
/// again. One call ends earlier.
const WAIT_MS: u64 = 10 * 60 * 1_000;
const QUEUED_WAIT_MS: u64 = 15 * 1_000;
/// A follower that panics this often in a row gives up.
const MAX_PANICS: u32 = 3;

const NO_REPLY: &str = "(The thread in the linked environment ended without a reply.)";
const NO_RUN: &str = "The thread in the linked environment has no run to follow.";

/// A linked environment that does not answer is asked again, ever less often.
fn retries() -> Schedule {
    Schedule::exponential(Duration::from_secs(2)).at_most(Duration::from_secs(5 * 60))
}

struct Following {
    /// Asked for while it ran, so it looks once more before it ends.
    again: bool,
    told: Told,
}

/// The tasks that are followed now.
#[derive(Default)]
pub(super) struct Followed(Mutex<HashMap<NodeId, Following>>);

impl Followed {
    fn all(&self) -> MutexGuard<'_, HashMap<NodeId, Following>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether to look once more. If not, the task counts as not followed from
    /// here on, in one step, so that no request between the two is lost.
    fn goes_on(&self, task: &NodeId) -> bool {
        let mut all = self.all();
        let asked = { all.get_mut(task) }.is_some_and(|it| std::mem::take(&mut it.again));
        if !asked {
            all.remove(task);
        }
        asked
    }
}

/// Refusals that following again does not change: the link was revoked, expired
/// or forgotten, or the thread or the run there is gone.
fn is_final(refused: &AgentToolFailure) -> bool {
    matches!(
        refused.code,
        "capability_denied" | "thread_not_found" | "run_not_found"
    )
}

fn is_mode_refusal(refused: &AgentToolFailure) -> bool {
    matches!(
        refused.code,
        "runtime_mode_escalation_denied" | "interaction_mode_escalation_denied"
    )
}

fn is_over(status: &str) -> bool {
    matches!(
        status,
        "completed" | "failed" | "cancelled" | "interrupted" | "rolled_back"
    )
}

/// A panic as an answer, so that a retry covers it.
async fn caught<T>(work: impl Future<Output = T>) -> Option<T> {
    let done = AssertUnwindSafe(work).catch_unwind().await;
    done.inspect_err(|_| tracing::warn!("a follower of a task in a linked environment panicked"))
        .ok()
}

impl Tasks {
    /// At most one follower per task.
    pub(super) fn follow_one(&self, parent: &ThreadId, task: &NodeId, told: Vec<String>) {
        let told = {
            let mut all = self.0.followed.all();
            if let Some(running) = all.get_mut(task) {
                told.iter().for_each(|id| running.told.add(id));
                running.again = true;
                return;
            }
            let told = Told::new(told);
            let following = Following {
                again: false,
                told: told.clone(),
            };
            all.insert(task.clone(), following);
            told
        };
        let (this, parent, task) = (self.clone(), parent.clone(), task.clone());
        let stop = self.0.stop.get().cloned().unwrap_or_default();
        tokio::spawn(async move {
            let follow = async {
                loop {
                    this.follow_to_end(&parent, &task, &told).await;
                    if !this.0.followed.goes_on(&task) {
                        break;
                    }
                }
            };
            stop.run_until_cancelled(follow).await;
        });
    }

    /// Follows what a restart left open. An answer that came while this server
    /// was down has to take back a wake that is queued still.
    pub(super) async fn recover(&self) -> Result<(), Failed> {
        let reads = self.services().reads.get();
        let open = reads.open_remote_tasks().await.map_err(here)?;
        let mut parents: HashMap<ThreadId, HashMap<String, Vec<String>>> = HashMap::new();
        for (parent, task) in open {
            if !parents.contains_key(&parent) {
                let filter = RecordFilter {
                    run_statuses: Some(vec![RunStatus::Queued]),
                    ..RecordFilter::default()
                };
                let read = reads.thread_records(&parent, &[RecordField::Runs], filter);
                let runs = read.await.map(|read| read.runs).unwrap_or_default();
                parents.insert(parent.clone(), queued_questions(&runs));
            }
            let queued = parents.get_mut(&parent);
            let told = queued.and_then(|queued| queued.remove(&encoded(task.as_str())));
            self.follow_one(&parent, &task, told.unwrap_or_default());
        }
        Ok(())
    }

    async fn pause(&self, delay: Option<Duration>) {
        let clock = self.services().env.get().clock.clone();
        clock.sleep(delay.unwrap_or_default()).await;
    }

    /// Tries until it works.
    async fn insist<F: Future<Output = Result<(), Failed>>>(&self, attempt: impl Fn() -> F) {
        let schedule = retries();
        let mut run = schedule.run();
        while !matches!(caught(attempt()).await, Some(Ok(()))) {
            let now = self.services().env.get().clock.monotonic();
            self.pause(run.next(now, &SystemRandom)).await;
        }
    }

    async fn follow_to_end(&self, parent: &ThreadId, task: &NodeId, told: &Told) {
        let schedule = retries();
        let mut run = schedule.run();
        let mut panics = 0;
        loop {
            let looked = caught(self.look(parent, task, told)).await;
            let failed = match looked {
                Some(Ok(true)) => break,
                Some(Ok(false)) => {
                    panics = 0;
                    continue;
                }
                Some(Err(Failed::There(refused))) => {
                    match caught(self.end_refused(parent, task, refused)).await {
                        Some(Ok(())) => break,
                        ended => ended.map(Result::err),
                    }
                }
                Some(Err(failed)) => Some(Some(failed)),
                None => None,
            };
            match failed {
                Some(error) => {
                    panics = 0;
                    let error = error.map(|error| error.to_string()).unwrap_or_default();
                    tracing::debug!(%task, error, "a task in a linked environment is asked for again later");
                }
                None => panics += 1,
            }
            if panics >= MAX_PANICS {
                self.insist(|| self.give_up(parent, task)).await;
                break;
            }
            let now = self.services().env.get().clock.monotonic();
            self.pause(run.next(now, &SystemRandom)).await;
        }
        self.insist(|| self.sync_questions(parent, task, told, &[]))
            .await;
    }

    /// Fails the task if the refusal is final: nothing is left there to stop, or
    /// there is no link to reach it by. If it is not, it comes back.
    async fn end_refused(
        &self,
        parent: &ThreadId,
        task: &NodeId,
        refused: AgentToolFailure,
    ) -> Result<(), Failed> {
        let is_final = is_final(&refused)
            // A link that was forgotten here reads as a bad request only.
            || refused.code == "invalid_request" && self.is_unlinked(parent, task).await;
        if !is_final {
            return Err(refused.into());
        }
        let (_, stored) = self.task(parent, task).await?;
        let remote = stored.as_ref().and_then(|task| present(&task.remote_child));
        self.complete(Ended {
            parent,
            task,
            status: "failed",
            result: &refused.message,
            stopped_there: Some("stopped"),
            stop_count: remote.and_then(stop_count),
            answer: None,
        })
        .await
    }

    async fn is_unlinked(&self, parent: &ThreadId, task: &NodeId) -> bool {
        let Ok((_, task)) = self.task(parent, task).await else {
            return false;
        };
        let remote = task.as_ref().and_then(|task| present(&task.remote_child));
        let Some(remote) = remote else {
            return true;
        };
        let environment = remote.environment_id.as_str();
        let link = self.services().linked.get().find(environment).await;
        link.is_ok_and(|link| link.is_none())
    }

    async fn give_up(&self, parent: &ThreadId, task: &NodeId) -> Result<(), Failed> {
        let (_, stored) = self.task(parent, task).await?;
        // One with its result keeps it: ending it again would owe a stop there.
        let stored = stored.filter(|task| task.result.is_none());
        let Some(remote) = stored.as_ref().and_then(|task| present(&task.remote_child)) else {
            return Ok(());
        };
        let result = format!(
            "Following the thread {} in {} failed repeatedly, so it may still run there (task_cancel stops it).",
            remote.thread_id, remote.label
        );
        self.complete(Ended {
            parent,
            task,
            status: "failed",
            result: &result,
            stopped_there: None,
            stop_count: None,
            answer: None,
        })
        .await
    }

    /// Stops a task there that ended here first, maybe while its follower could
    /// not reach the other machine, or before a restart.
    async fn stop_ended(
        &self,
        parent: &ThreadId,
        task: &Subagent,
        remote: &RemoteChild,
    ) -> Result<bool, Failed> {
        let is_cancelled = matches!(task.status.as_str(), "cancelled" | "interrupted");
        let stopped = present(&remote.stopped_there).copied();
        let owes_stop = stopped == Some(false) || is_cancelled && stopped != Some(true);
        let Some(result) = task.result.as_ref().filter(|_| owes_stop) else {
            return Ok(true);
        };
        let count = stop_count(remote);
        let mut key = count.map_or_else(|| "stop".to_owned(), |count| format!("stop-{count}"));
        // A follow-up shares the thread there and counts its own stops.
        if let Some(run) = present(&remote.run_id) {
            key = format!("{key}:{run}");
        }
        match self.stop_task(&Parent(parent), remote, &key, None).await {
            // The thread there may do more than this side now, say because the
            // parent was lowered. No retry changes that.
            Err(refused) if is_mode_refusal(&refused) => {
                let reason = refused.message;
                tracing::warn!(task = %task.id, reason, "a linked environment refused to stop a task");
            }
            stopped => stopped?,
        }
        self.complete(Ended {
            parent,
            task: &task.id,
            status: terminal_status(task.status.as_str()),
            result,
            stopped_there: Some("stopped"),
            stop_count: count,
            answer: None,
        })
        .await?;
        self.is_settled(parent, &task.id).await
    }

    /// Whether nothing of the task is left there. A cancel that came while the
    /// reply was read keeps its result, and still owes a stop for what may
    /// follow the run. The next look sends it.
    async fn is_settled(&self, parent: &ThreadId, task: &NodeId) -> Result<bool, Failed> {
        let (_, task) = self.task(parent, task).await?;
        let remote = task.as_ref().and_then(|task| present(&task.remote_child));
        Ok(remote.is_some_and(|remote| remote.stopped_there == Some(Some(true))))
    }

    /// Comes back when the task ended here.
    async fn ended_here(&self, parent: &ThreadId, task: &NodeId, after: i64) {
        let mut events = self.services().sink.get().subscribe(Subscription {
            thread_id: Some(parent.clone()),
            after_sequence: after,
            kind: Some("subagent.updated"),
            ..Subscription::default()
        });
        while let Some(event) = events.next().await {
            let Ok(event) = event else { break };
            if let EventBody::SubagentUpdated(changed) = &event.event.body
                && changed.id == *task
                && changed.result.is_some()
            {
                return;
            }
        }
        std::future::pending::<()>().await;
    }

    /// One wait on the thread there. `true` once the task is done here.
    async fn look(&self, parent: &ThreadId, task_id: &NodeId, told: &Told) -> Result<bool, Failed> {
        let sink = self.services().sink.get();
        let after = sink.latest_sequence(Some(parent)).await.map_err(here)?;
        let (_, task) = self.task(parent, task_id).await?;
        let Some(task) = task else {
            return Ok(true);
        };
        let Some(remote) = present(&task.remote_child) else {
            return Ok(true);
        };
        if task.result.is_some() {
            return self.stop_ended(parent, &task, remote).await;
        }
        let is_queued = task.status.as_str() == "pending";
        let mut wait = json!({
            "threadId": remote.thread_id,
            // A run in the queue is looked at soon, to see it begin.
            "timeoutMs": if is_queued { QUEUED_WAIT_MS } else { WAIT_MS },
            // A run there that ended may still wait for its own tasks to wake it
            // for the answer. An older environment ignores this.
            "untilDelegatedWorkSettled": true,
        });
        if let Some(run) = present(&remote.run_id) {
            wait["runId"] = json!(run);
        }
        let caller = Parent(parent);
        let wait = self.call(&caller, remote, "t3_thread_wait", wait, Some(told.cursor()));
        let waited = tokio::select! {
            waited = wait => waited?,
            () = self.ended_here(parent, task_id, after) => return Ok(false),
        };
        let status = waited["status"].as_str().unwrap_or_default();
        let questions = waited.get("pendingQuestionRequestIds").and_then(ids);
        if let Some(questions) = &questions {
            self.sync_questions(parent, task_id, told, questions)
                .await?;
        }
        if waited["timedOut"] == true || questions.is_some() {
            if is_queued && status != "queued" {
                self.begin(parent, task_id).await?;
            }
            return Ok(false);
        }
        let Some(run) = waited["runId"].as_str() else {
            // Recorded without a run, and the thread there has none.
            let wanted = Wanted {
                run: None,
                failed: false,
                probe_end: true,
            };
            let reply = self.last_reply(&caller, remote, wanted).await?;
            self.complete(Ended {
                parent,
                task: task_id,
                status: reply.text.as_ref().map_or("failed", |_| "completed"),
                result: reply.text.as_deref().unwrap_or(NO_RUN),
                stopped_there: Some("ran-out"),
                stop_count: None,
                answer: None,
            })
            .await?;
            return self.is_settled(parent, task_id).await;
        };
        if !is_over(status) {
            return Ok(false);
        }
        let answered = &waited["resultRun"];
        let answered = match (answered["runId"].as_str(), answered["status"].as_str()) {
            (Some(other), Some(status))
                if other == run || !self.is_shared(parent, &task, remote).await? =>
            {
                (other, status)
            }
            _ => (run, status),
        };
        self.take_answer(parent, task_id, remote, answered).await?;
        self.is_settled(parent, task_id).await
    }

    /// The run there began.
    async fn begin(&self, parent: &ThreadId, task: &NodeId) -> Result<(), Failed> {
        let started = self.dispatch(json!({
            "type": "delegated_task.remote.start",
            "commandId": format!("command:remote-task-start:{task}"),
            "parentThreadId": parent,
            "taskId": task,
        }));
        let Err(refused) = started.await else {
            return Ok(());
        };
        // It may have ended here meanwhile.
        let (_, stored) = self.task(parent, task).await?;
        match stored.is_some_and(|task| task.status.as_str() == "pending") {
            true => Err(refused),
            false => Ok(()),
        }
    }

    /// Whether the run that answered may be another task's. An older environment
    /// names the thread's latest answer, and nothing here says which run
    /// continued which. So while another task shares the thread, only the run
    /// that was waited for counts.
    async fn is_shared(
        &self,
        parent: &ThreadId,
        task: &Subagent,
        remote: &RemoteChild,
    ) -> Result<bool, Failed> {
        let reads = self.services().reads.get();
        let all = reads.thread_records(parent, &[RecordField::Subagents], RecordFilter::default());
        let all = all.await.map_err(here)?.subagents;
        let own = all.iter().find(|it| it.id == task.id);
        let recorded = own.and_then(|task| task.started_at);
        let shares = all.iter().any(|other| {
            other.id != task.id
                && present(&other.remote_child).is_some_and(|there| {
                    there.environment_id == remote.environment_id
                        && there.thread_id == remote.thread_id
                })
                // One that was done before this began ran before it there.
                && match (recorded, other.completed_at) {
                    (Some(recorded), Some(completed)) => completed > recorded,
                    _ => true,
                }
        });
        if !shares {
            return Ok(false);
        }
        // A lookup that fails is no sign of an older environment.
        let environment = remote.environment_id.as_str();
        let by_run = self.services().linked.get().waits_by_run(environment).await;
        by_run
            .map(|by_run| !by_run)
            .map_err(|error| here(error.message))
    }

    async fn take_answer(
        &self,
        parent: &ThreadId,
        task: &NodeId,
        remote: &RemoteChild,
        (run, status): (&str, &str),
    ) -> Result<(), Failed> {
        let key = json!([parent, remote.environment_id, remote.thread_id, run]);
        let key = talia_json::canonical_digest(&key);
        let _first = self.0.answers.lock(key).await;
        let filter = RecordFilter {
            subagent_remote_result: Some(RemoteResult {
                environment_id: remote.environment_id.to_string(),
                thread_id: remote.thread_id.clone(),
                run_id: RunId::new(run).map_err(here)?,
                shared: false,
            }),
            ..RecordFilter::default()
        };
        let reads = self.services().reads.get();
        let owner = reads.thread_records(parent, &[RecordField::Subagents], filter);
        let owner = owner.await.map_err(here)?.subagents.into_iter().next();
        let taken = owner.and_then(|owner| {
            let model = present(&owner.executed_model).map(ToString::to_string);
            Some((owner.result?, model))
        });
        let (text, model) = match taken {
            Some((text, model)) => (Some(text), model),
            None => {
                let wanted = Wanted {
                    run: Some(run),
                    failed: status == "failed",
                    probe_end: status == "completed",
                };
                let reply = self.last_reply(&Parent(parent), remote, wanted).await?;
                (reply.text, reply.model)
            }
        };
        self.complete(Ended {
            parent,
            task,
            status: terminal_status(status),
            result: text.as_deref().unwrap_or(NO_REPLY),
            stopped_there: Some("ran-out"),
            stop_count: None,
            answer: Some((run, model.as_deref())),
        })
        .await
    }
}

fn ids(list: &Value) -> Option<Vec<String>> {
    let ids = list.as_array()?.iter();
    Some(
        ids.filter_map(|id| id.as_str().map(str::to_owned))
            .collect(),
    )
}
