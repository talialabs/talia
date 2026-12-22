//! `t3_thread_wait` (`waitForThread` of both services).

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use talia_contracts::{
    OrchestrationV2AppThreadForkedFrom as ForkedFrom,
    OrchestrationV2DelegatedCompletionTaskDeliveryState as Delivery,
    OrchestrationV2RuntimeRequestResponseCapability as Capability,
    OrchestrationV2RuntimeRequestStatus as RequestStatus, OrchestrationV2SubagentOrigin as Origin,
};
use talia_kernel::{DelegatedTasks, RecordFilter};
use talia_model::{RecordField, Run, RunId, RunStatus, Thread, ThreadId};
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
fn timeout(arguments: &Map<String, Value>) -> Result<Duration, ToolError> {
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

/// What a run's work came to.
struct Look {
    run: Option<Run>,
    /// There is nothing more to wait for.
    settled: bool,
    /// The run whose reply answers, for a wait on delegated work.
    result: Option<Run>,
}

struct Waited<'a> {
    services: &'a Services,
    /// Set for `untilDelegatedWorkSettled`.
    delegated: Option<&'a Arc<dyn DelegatedTasks>>,
    thread: ThreadId,
    named: Option<RunId>,
    until_output: bool,
    /// The run that is followed, once one is chosen.
    chosen: Option<RunId>,
    /// How often it looks.
    every: Duration,
}

impl Waited<'_> {
    /// The run as it is, and whether there is nothing more to wait for.
    async fn look(&mut self) -> Result<(Option<Run>, bool), ToolError> {
        let reads = self.services.reads()?;
        let records =
            reads.thread_records(&self.thread, &[RecordField::Runs], RecordFilter::default());
        let runs = records.await.map_err(failed)?.runs;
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
        self.chosen = Some(found.id.clone());
        let ended = matches!(
            found.status,
            RunStatus::Completed
                | RunStatus::Failed
                | RunStatus::Cancelled
                | RunStatus::Interrupted
                | RunStatus::RolledBack
        );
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
        };
        if let (true, Some(delegated), Some(run)) = (look.settled, self.delegated, &look.run) {
            let anchor = self.named.is_some().then_some(run);
            let result = delegated.work_result(&self.thread, run, anchor).await;
            look.result = result.map_err(unavailable)?;
            look.settled = look.result.is_some();
        }
        Ok(look)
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
            chosen: None,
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
        self.only_here(arguments).await?;
        self.caller(caller).await?;
        let named = id_argument(arguments, "threadId").unwrap_or_default();
        let found = match ThreadId::try_from(named.to_owned()) {
            Ok(id) => self.reads()?.find_thread(&id).await.map_err(failed)?,
            Err(_) => None,
        };
        let Some(target) = found.filter(|thread| thread.deleted_at.is_none()) else {
            let message = format!("Thread {named} was not found.");
            return Err(self.not_found(named, &message).await);
        };
        let limit = timeout(arguments)?;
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
            chosen: None,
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
            && self
                .wakes_caller(&caller.grant.thread_id, &target, run)
                .await?
        {
            result["next"] = json!(WAKES);
        }
        Ok(output("t3_thread_wait", &result))
    }
}
