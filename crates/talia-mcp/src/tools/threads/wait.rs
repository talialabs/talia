//! `t3_thread_wait` (`waitForThread` of both services).

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use talia_contracts::{
    OrchestrationV2AppThreadForkedFrom as ForkedFrom,
    OrchestrationV2DelegatedCompletionTaskDeliveryState as Delivery,
    OrchestrationV2RuntimeRequestKind as RequestKind,
    OrchestrationV2RuntimeRequestKindVariant1 as OtherKind,
    OrchestrationV2RuntimeRequestResponseCapability as Capability,
    OrchestrationV2RuntimeRequestStatus as RequestStatus, OrchestrationV2SubagentOrigin as Origin,
};
use talia_kernel::{DelegatedTasks, RecordFilter};
use talia_model::{NodeId, RecordField, Run, RunId, RunStatus, Thread, ThreadId};
use talia_prims::clock;

use super::{Services, output};
use crate::caller::Caller;
use crate::tool::{ToolError, ToolOutput};
use crate::tools::access::{failed, id_argument, unavailable};

const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const MAX_TIMEOUT_MS: u64 = 45_000;
const POLL: Duration = Duration::from_millis(100);
/// `ORCHESTRATOR_MCP_RUNNING_TASK_NEXT`.
const WAKES: &str = "Completion wakes this thread. Do not wait on it or poll it. Continue other work, and end your turn when none is left.";

fn refused(code: &str, message: String) -> ToolError {
    ToolError::orchestrator(code, message)
}

/// `validateThreadWaitTimeoutMs`.
pub(in crate::tools) fn wait_timeout(
    arguments: &Map<String, Value>,
) -> Result<Duration, ToolError> {
    let Some(asked) = arguments.get("timeoutMs").and_then(Value::as_f64) else {
        return Ok(Duration::from_millis(DEFAULT_TIMEOUT_MS));
    };
    let invalid = |message| Err(refused("invalid_request", message));
    if !asked.is_finite() || asked < 1.0 {
        return invalid(format!(
            "timeoutMs ({asked}) must be between 1 and {MAX_TIMEOUT_MS} ms for t3_thread_wait (default {DEFAULT_TIMEOUT_MS})."
        ));
    }
    if asked > MAX_TIMEOUT_MS as f64 {
        return invalid(format!(
            "timeoutMs ({asked}) exceeds the {MAX_TIMEOUT_MS} ms maximum for t3_thread_wait. Pass timeoutMs <= {MAX_TIMEOUT_MS} (default {DEFAULT_TIMEOUT_MS}) and call again on timeout."
        ));
    }
    Ok(Duration::from_secs_f64(asked / 1000.0))
}

/// A linked environment's wait. Older ones ask for longer than is allowed, and
/// take a refusal for the end of the task.
fn linked_timeout(arguments: &Map<String, Value>) -> Duration {
    let asked = arguments.get("timeoutMs").and_then(Value::as_f64);
    let asked = asked.unwrap_or(DEFAULT_TIMEOUT_MS as f64);
    Duration::from_secs_f64(asked.clamp(1.0, MAX_TIMEOUT_MS as f64) / 1000.0)
}

/// `runOutcome`: a run that ended while a restart took its awaited background
/// work away did not do what it was asked.
fn outcome(run: &Run) -> RunStatus {
    let lost = run
        .restart_cancelled_background_work
        .iter()
        .flatten()
        .flatten();
    let awaited = { lost.into_iter() }.any(|work| {
        let work = talia_contracts::stored::to_value(work).unwrap_or_default();
        !work["awaited"].is_null() || !matches!(work["kind"].as_str(), Some("shell" | "monitor"))
    });
    match run.status {
        RunStatus::Completed | RunStatus::Cancelled if awaited => RunStatus::Interrupted,
        status => status,
    }
}

fn has_ended(status: RunStatus) -> bool {
    matches!(
        status,
        RunStatus::Completed
            | RunStatus::Failed
            | RunStatus::Cancelled
            | RunStatus::Interrupted
            | RunStatus::RolledBack
    )
}

/// What a run's work came to.
struct Look {
    /// The run, or the one that goes on with it after a restart.
    run: Option<Run>,
    /// There is nothing more to wait for.
    settled: bool,
    /// The run whose reply answers, for a wait on delegated work.
    result: Option<Run>,
    /// The open questions, when they are others than the caller knows of.
    questions: Option<Vec<String>>,
}

struct Waited<'a> {
    services: &'a Services,
    /// Set for `untilDelegatedWorkSettled`.
    delegated: Option<&'a Arc<dyn DelegatedTasks>>,
    thread: ThreadId,
    named: Option<RunId>,
    until_output: bool,
    /// The digest of the open questions a linked environment knows of.
    question_cursor: Option<&'a str>,
    /// The run that is followed, once one is chosen.
    chosen: Option<RunId>,
    /// The run whose work a wait that named one is for.
    anchor: Option<Run>,
    /// How often it looks.
    every: Duration,
}

impl Waited<'_> {
    async fn runs(&self) -> Result<Vec<Run>, ToolError> {
        let reads = self.services.reads()?;
        let records =
            reads.thread_records(&self.thread, &[RecordField::Runs], RecordFilter::default());
        Ok(records.await.map_err(failed)?.runs)
    }

    /// The run that took over the message of `run`: "Send now" cancels a queued
    /// run and moves its message into the running turn, which then answers for
    /// it (`steeredIntoRunId`).
    async fn steered_into<'a>(
        &self,
        runs: &'a [Run],
        run: &Run,
    ) -> Result<Option<&'a Run>, ToolError> {
        if run.status != RunStatus::Cancelled {
            return Ok(None);
        }
        let filter = RecordFilter {
            message_ids: Some(vec![run.user_message_id.clone()]),
            ..RecordFilter::default()
        };
        let reads = self.services.reads()?;
        let found = reads.thread_records(&self.thread, &[RecordField::Messages], filter);
        let messages = found.await.map_err(failed)?.messages;
        let moved_to = messages.first().and_then(|message| message.run_id.as_ref());
        Ok(moved_to
            .filter(|id| **id != run.id)
            .and_then(|id| runs.iter().find(|other| other.id == *id)))
    }

    /// Whether nothing goes on with `run`: it has ended, and it is none that a
    /// restart cut and the server has yet to go on with
    /// (`restartContinuationPending`).
    async fn is_the_end(&self, run: &Run) -> Result<bool, ToolError> {
        if !has_ended(run.status) {
            return Ok(false);
        }
        let effect = format!("effect:restart-continuation:{}", run.id);
        let pending = self.services.reads()?.effect_is_unsettled(&effect).await;
        if pending.unwrap_or(false) {
            return Ok(false);
        }
        if run.status == RunStatus::Completed {
            return Ok(true);
        }
        // The server may have gone on with it since `run` was read.
        let runs = self.runs().await?;
        Ok(talia_rules::latest_restart_continuation(&runs, run).id == run.id)
    }

    /// The run as it is, and whether there is nothing more to wait for. A
    /// restart cuts a run and goes on with it in a new one, which then answers.
    async fn look(&mut self) -> Result<(Option<Run>, bool), ToolError> {
        let runs = self.runs().await?;
        let wanted = self.chosen.as_ref().or(self.named.as_ref());
        let found = match wanted {
            Some(id) => runs.iter().find(|run| run.id == *id),
            None => talia_rules::latest_unheld_run(&runs),
        };
        let Some(mut found) = found else {
            return match wanted {
                Some(id) => Err(refused(
                    "run_not_found",
                    format!("Run {id} does not belong to thread {}.", self.thread),
                )),
                None => Ok((None, true)),
            };
        };
        if self.named.is_none() && found.status == RunStatus::Cancelled {
            let earlier: Vec<Run> = { runs.iter() }
                .filter(|run| run.ordinal <= found.ordinal)
                .cloned()
                .collect();
            if let Some(id) = talia_rules::latest_unheld_run(&earlier).map(|run| run.id.clone()) {
                found = runs.iter().find(|run| run.id == id).unwrap_or(found);
            }
        }
        if self.named.as_ref() == Some(&found.id) {
            found = self.steered_into(&runs, found).await?.unwrap_or(found);
            self.anchor = Some(found.clone());
        }
        self.chosen = Some(found.id.clone());
        let found = talia_rules::latest_restart_continuation(&runs, found);
        let ended = self.is_the_end(found).await?;
        let run = talia_contracts::stored::to_value(found).unwrap_or_default();
        let owes_output = self.until_output
            && found.status == RunStatus::Completed
            && !run["outputSchema"].is_null()
            && run["output"].is_null();
        Ok((Some(found.clone()), ended && !owes_output))
    }

    /// The run, and for a wait on delegated work whether all of it is done.
    async fn evaluate(&mut self) -> Result<Look, ToolError> {
        let (run, settled) = self.look().await?;
        let mut look = Look {
            run,
            settled,
            result: None,
            questions: None,
        };
        let mut runs: Vec<Run> = look.run.iter().cloned().collect();
        if let (true, Some(delegated), Some(run)) = (look.settled, self.delegated, &look.run) {
            let anchor = self.anchor.as_ref();
            let work = delegated.work_result(&self.thread, run, anchor).await;
            let work = work.map_err(unavailable)?;
            look.result = work.result;
            look.settled = look.result.is_some();
            runs = work.runs;
        }
        // Without a run upstream does not look at questions.
        if let (Some(cursor), Some(_)) = (self.question_cursor, &look.run) {
            let questions = self.blocking_questions(&runs).await?;
            if talia_json::canonical_digest(&json!(questions)) != cursor {
                look.settled = true;
                look.result = None;
                look.questions = Some(questions);
            }
        }
        Ok(look)
    }

    /// The questions the work of `runs` waits on (`blockingQuestions`).
    async fn blocking_questions(&self, runs: &[Run]) -> Result<Vec<String>, ToolError> {
        let active: Vec<&RunId> = { runs.iter() }
            .filter(|run| !has_ended(run.status) && run.status != RunStatus::Queued)
            .map(|run| &run.id)
            .collect();
        if active.is_empty() {
            return Ok(Vec::new());
        }
        let reads = self.services.reads()?;
        let filter = RecordFilter {
            runtime_request_statuses: Some(vec!["pending"]),
            ..RecordFilter::default()
        };
        let fields = [RecordField::RuntimeRequests, RecordField::Nodes];
        let found = reads.thread_records(&self.thread, &fields, filter);
        let found = found.await.map_err(failed)?;
        let asked_by_active = |node: &NodeId| {
            let node = found.nodes.iter().find(|it| it.id == *node);
            let run = node.and_then(|node| node.run_id.as_ref());
            run.is_some_and(|run| active.contains(&run))
        };
        let mut questions: Vec<String> = { found.runtime_requests.iter() }
            .filter(|request| {
                request.kind == RequestKind::Variant1(OtherKind::UserInput)
                    && request.status == RequestStatus::Pending
                    && matches!(request.response_capability, Capability::Live(_))
                    && asked_by_active(&request.node_id)
            })
            .map(|request| request.id.to_string())
            .collect();
        questions.sort_by(|left, right| left.encode_utf16().cmp(right.encode_utf16()));
        Ok(questions)
    }

    async fn settled(&mut self, services: &Services) -> Result<Look, ToolError> {
        loop {
            let look = self.evaluate().await?;
            if look.settled {
                return Ok(look);
            }
            services.env.get().clock.sleep(self.every).await;
        }
    }
}

impl Services {
    /// Whether the run a wait gave up on is work the caller delegated, whose end
    /// wakes it (`wakesCaller`).
    async fn wakes_caller(
        &self,
        caller: &ThreadId,
        target: &Thread,
        run: &Run,
    ) -> Result<bool, ToolError> {
        let of_run = run.delegated_task_id.as_ref().and_then(Option::as_ref);
        let of_fork = match &target.forked_from {
            Some(ForkedFrom::Node(from)) => Some(&from.node_id),
            _ => None,
        };
        let Some(task_id) = of_run.or(of_fork) else {
            return Ok(false);
        };
        if outcome(run) == RunStatus::Waiting {
            return Ok(false);
        }
        let reads = self.reads()?;
        let records =
            reads.thread_records(caller, &[RecordField::Subagents], RecordFilter::default());
        let tasks = records.await.map_err(failed)?.subagents;
        let owned = tasks.iter().any(|task| {
            let delivery = task.completion_delivery.as_ref().and_then(Option::as_ref);
            task.id == *task_id
                && task.origin == Origin::AppOwned
                && task.thread_id == *caller
                && task.child_thread_id.as_ref() == Some(&target.id)
                && delivery.is_none_or(|delivery| delivery.state != Delivery::Disposed)
                && (of_run.is_some() || task.result.is_none())
        });
        if !owned {
            return Ok(false);
        }
        // A child that waits on a question or an approval needs an answer, not a wake.
        let fields = [RecordField::RuntimeRequests];
        let records = reads.thread_records(&target.id, &fields, RecordFilter::default());
        let requests = records.await.map_err(failed)?.runtime_requests;
        Ok(!requests.iter().any(|request| {
            request.status == RequestStatus::Pending
                && matches!(request.response_capability, Capability::Live(_))
        }))
    }

    /// How a run and the work it delegated came to an end, however long that
    /// takes (`waitForThread` with `untilDelegatedWorkSettled`).
    pub(super) async fn work_end(
        &self,
        delegated: &Arc<dyn DelegatedTasks>,
        thread: ThreadId,
        run: RunId,
        every: Duration,
    ) -> Result<Option<RunStatus>, ToolError> {
        let mut waited = Waited {
            services: self,
            delegated: Some(delegated),
            thread,
            named: Some(run),
            until_output: false,
            question_cursor: None,
            chosen: None,
            anchor: None,
            every,
        };
        let look = waited.settled(self).await?;
        Ok(look.result.or(look.run).as_ref().map(outcome))
    }

    pub(super) async fn wait_for_thread(
        &self,
        caller: &Arc<Caller>,
        arguments: &Map<String, Value>,
        delegated: Option<&Arc<dyn DelegatedTasks>>,
    ) -> Result<ToolOutput, ToolError> {
        self.caller(caller).await?;
        let named = id_argument(arguments, "threadId").unwrap_or_default();
        let found = match ThreadId::try_from(named.to_owned()) {
            Ok(id) => self.reads()?.find_thread(&id).await.map_err(failed)?,
            Err(_) => None,
        };
        let Some(target) = found.filter(|thread| thread.deleted_at.is_none()) else {
            let message = format!("Thread {named} was not found.");
            return Err(self.not_found(caller, named, &message).await);
        };
        let link = caller.link();
        let limit = match link {
            Some(_) => linked_timeout(arguments),
            None => wait_timeout(arguments)?,
        };
        let asks_work = arguments.get("untilDelegatedWorkSettled") == Some(&Value::Bool(true));
        if asks_work && delegated.is_none() {
            return Err(refused(
                "invalid_request",
                "untilDelegatedWorkSettled is not built on this server yet. Call again without untilDelegatedWorkSettled.".to_owned(),
            ));
        }
        let run_id = id_argument(arguments, "runId");
        let mut waited = Waited {
            services: self,
            delegated: delegated.filter(|_| asks_work),
            thread: target.id.clone(),
            named: run_id.and_then(|id| RunId::new(id).ok()),
            until_output: arguments.get("untilOutput") == Some(&Value::Bool(true)),
            question_cursor: link.and_then(|link| link.question_cursor.as_deref()),
            chosen: None,
            anchor: None,
            every: POLL,
        };
        let clock = Arc::clone(&self.env.get().clock);
        let settled = clock::timeout(clock.as_ref(), limit, waited.settled(self)).await;
        let look = match settled {
            Some(look) => look?,
            None => waited.evaluate().await?,
        };
        let (run, timed_out) = (look.run, !look.settled);
        let mut result = json!({
            "threadId": target.id,
            "runId": run.as_ref().map(|run| &run.id),
            "status": run.as_ref().map_or("idle", |run| outcome(run).as_str()),
            "timedOut": timed_out,
        });
        if let Some(questions) = &look.questions {
            result["pendingQuestionRequestIds"] = json!(questions);
        }
        let stored = run
            .as_ref()
            .and_then(|run| talia_contracts::stored::to_value(run).ok());
        if let Some(value) = stored
            .as_ref()
            .and_then(|run| run.get("output")?.get("value"))
        {
            result["output"] = value.clone();
        }
        if let Some(answering) = &look.result {
            result["resultRun"] = json!({
                "runId": answering.id,
                "status": outcome(answering).as_str(),
            });
        }
        if timed_out
            && let Some(run) = &run
            && let Some(own) = caller.thread_id()
            && self.wakes_caller(own, &target, run).await?
        {
            result["next"] = json!(WAKES);
        }
        Ok(output("t3_thread_wait", &result))
    }
}
