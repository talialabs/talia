//! The end of a turn, however it comes.

use indexmap::IndexMap;
use talia_contracts::{
    OrchestrationV2ProviderGoalStatus, OrchestrationV2ProviderThreadStatus, TrimmedNonEmptyString,
};
use talia_model::*;
use talia_prims::js;
use talia_provider::{
    AdapterEvent, Disposition, ModelCooldown, SteerStatus, TerminalStatus, TurnFailure,
};

use crate::api::{Action, ProcessFailure};
use crate::assistant::Published;
use crate::failure::{self, Class, NewFailure, RETRY_BUDGET_MS};
use crate::frames::{ResultFrame, str_of};
use crate::items::{Common, Status, driver, item};
use crate::session::{ClaudeEvents, EchoMode, Goal, Process, steer_event};
use crate::tools::ToolCall;
use crate::turn::{Compaction, Frame, TurnState};
use crate::usage::{LedgerUsage, ResultUsage, turn_token_usage};

/// How a turn ends.
pub(crate) struct Ending {
    pub status: Status,
    pub failure: Option<ProviderFailure>,
    pub result: Option<Frame>,
    pub cooldown: Option<ModelCooldown>,
    pub prompt_dropped: bool,
}

impl Ending {
    pub fn new(status: Status) -> Self {
        Self {
            status,
            failure: None,
            result: None,
            cooldown: None,
            prompt_dropped: false,
        }
    }

    pub fn failed(failure: ProviderFailure) -> Self {
        Self {
            failure: Some(failure),
            ..Self::new(Status::Failed)
        }
    }
}

pub(crate) fn join_texts(earlier: &str, current: &str) -> String {
    match (earlier.is_empty(), current.is_empty()) {
        (true, _) => current.to_owned(),
        (_, true) => earlier.to_owned(),
        _ => format!("{earlier}\n\n{current}"),
    }
}

impl ClaudeEvents {
    pub(crate) fn emit_compaction(
        &mut self,
        turn: &TurnState,
        compaction: &Compaction,
        tokens: (Option<u64>, Option<u64>),
    ) {
        let common = Common {
            ordinal: compaction.ordinal,
            status: compaction.status,
            title: Some(compaction.title.to_owned()),
            started_at: Some(compaction.started_at),
            completed_at: compaction.completed_at,
            updated_at: compaction.updated_at,
            ..turn.common(&compaction.native_id, self.now)
        };
        self.emit_item(
            item!(Compaction, OrchestrationV2TurnItemCompaction, common, {
                driver: Some(driver()),
                summary: compaction.summary.clone().map(Some),
                before_token_count: tokens.0.map(Some),
                after_token_count: tokens.1.map(Some),
            }),
        );
    }

    /// `finalizeActiveTurn`.
    pub(crate) fn finalize(&mut self, turn: &mut TurnState, mut ending: Ending) {
        // Stopped because Claude was silent too long: that is a failure.
        if ending.status == Status::Interrupted
            && let Some(failure) = turn.budget_failure.clone()
        {
            ending.status = Status::Failed;
            ending.failure = Some(failure);
        }
        let status = ending.status;
        let completed = status == Status::Completed;
        let now = self.now;
        turn.steers_closed = true;
        self.set_phase(None);
        if completed {
            self.finish_streams(turn);
            self.deliver_app_context(turn);
        } else {
            self.cut_off_streams(turn);
        }

        // A live Claude still reads a steer queued at a completed result; a stop
        // drops them unread. One whose process is gone stays pending and is sent
        // as the next turn.
        let steers = std::mem::take(&mut turn.pending_steers);
        let on_live_process = self
            .process
            .as_ref()
            .is_some_and(|process| process.id == turn.process);
        let echo = self.echo_mode_of(turn);
        for steer in steers.values() {
            if status == Status::Interrupted || on_live_process {
                let status = if completed {
                    SteerStatus::Completed
                } else {
                    SteerStatus::Cancelled
                };
                self.emit(steer_event(turn, &steer.message_id, status, false));
            }
        }

        if let Some(mut compaction) = turn.compaction.take()
            && compaction.status == Status::Running
        {
            let reason = ending
                .result
                .as_ref()
                .and_then(|frame| ResultFrame::of(&frame.message))
                .filter(ResultFrame::success)
                .map(|result| js::trim(result.text()).to_owned())
                .filter(|reason| !reason.is_empty());
            let failed = matches!(status, Status::Completed | Status::Failed);
            compaction.status = if completed { Status::Failed } else { status };
            compaction.title = if failed {
                "Context compaction failed"
            } else {
                "Context compaction stopped"
            };
            compaction.summary = reason.or(compaction.summary);
            compaction.completed_at = Some(now);
            compaction.updated_at = now;
            self.emit_compaction(turn, &compaction, (None, None));
        }

        if !completed {
            self.stop_workflows_of(turn, status);
        }

        // Calls of the main agent end with the turn; those of a subagent that
        // goes on do not.
        let running = self.child_threads_that_go_on(turn, completed);
        let (kept, ending_calls): (IndexMap<_, _>, IndexMap<_, _>) =
            std::mem::take(&mut self.subagent_calls)
                .into_iter()
                .partition(|(_, call): &(String, ToolCall)| running.contains(&call.thread_id));
        self.subagent_calls = kept;
        let open: Vec<ToolCall> = std::mem::take(&mut turn.tool_calls)
            .into_values()
            .chain(ending_calls.into_values())
            .collect();
        turn.stream_tools.clear();
        let call_status = if completed { Status::Failed } else { status };
        self.end_tool_calls(turn, open, call_status);

        let fallback = join_texts(
            &turn.assistant.earlier_fallback_text,
            &turn.assistant.fallback_text,
        );
        if turn.assistant.emitted.is_empty() && !fallback.is_empty() {
            let item = turn.assistant.fallback_item.clone();
            let reply = Published {
                item: &item,
                text: &fallback,
                status: Status::Completed,
                started_at: turn.started_at,
                created_at: None,
                at: now,
                final_answer: false,
            };
            self.publish(turn, reply);
        }

        let retry = turn.retry.take();
        if let Some(retry) = retry.as_ref().filter(|_| status != Status::Failed) {
            let item = failure::retry_item(
                turn,
                retry.ordinal,
                &retry.failure,
                &retry.retry,
                status,
                retry.started_at,
                now,
            );
            self.emit_item(item);
        }

        if status == Status::Interrupted
            && matches!(echo, Some(EchoMode::Early | EchoMode::ResultOnly))
        {
            for (uuid, steer) in steers.iter().filter(|(_, s)| !s.requeued_if_unread) {
                let text = format!(
                    "Claude did not confirm reading your steer before Stop. It may not have been delivered. Resend it if needed: \"{}\"",
                    steer.text
                );
                self.titled_notice(
                    turn,
                    &format!("unread-steer:{uuid}"),
                    "Steer delivery not confirmed",
                    &text,
                    false,
                );
            }
        }

        let prompt_dropped = !completed && ending.prompt_dropped;
        let terminal = match status {
            Status::Completed | Status::Running => TerminalStatus::Completed { reason: None },
            Status::Interrupted => TerminalStatus::Interrupted { reason: None },
            Status::Cancelled => TerminalStatus::Cancelled { reason: None },
            Status::Failed => {
                let ordinal = turn.ordinal(&format!("terminal-failure:{}", turn.id));
                TerminalStatus::Failed(Box::new(TurnFailure {
                    failure: ending
                        .failure
                        .take()
                        .unwrap_or_else(|| NewFailure::new(Class::ProviderError).build()),
                    item_ordinal: i64::try_from(ordinal).unwrap_or(i64::MAX),
                    item_id: None,
                    rate_limited: None,
                    model_cooldown: ending.cooldown.take(),
                    retry_started_at: retry.as_ref().map(|retry| retry.started_at),
                    retry: retry.map(|retry| retry.retry),
                    child_turns_continue: false,
                }))
            }
        };

        let result = ending.result.as_ref().map(|frame| &frame.message.raw);
        let mut record = turn.record(status, Some(now));
        record.prompt_dropped = prompt_dropped.then_some(Some(talia_contracts::lit::True));
        record.turn_token_usage = Some(turn_token_usage(
            result
                .map(|raw| ResultUsage {
                    success: str_of(raw, "subtype") == Some("success"),
                    usage: raw.get("usage"),
                    local_command: str_of(raw, "local_command").is_some_and(|c| !c.is_empty()),
                })
                .as_ref(),
            !turn.subagent_tasks.is_empty() || !turn.subagents_by_tool_use.is_empty(),
            completed,
            &turn.segment_usage,
            &turn.root_models,
            ending
                .result
                .as_ref()
                .and_then(|frame| LedgerUsage::add(turn.segment_ledger, frame.growth)),
        ));
        self.emit(AdapterEvent::TurnUpdated {
            thread: None,
            turn: Box::new(record),
            retained_requests: None,
        });

        let result = ending.result.as_ref().map(|frame| &*frame.message);
        let (thread, owes) = self.finished_thread(turn, status, result);
        self.remember_thread(thread.clone());
        self.emit_thread(thread, Some(owes));
        self.emit(AdapterEvent::TurnTerminal {
            provider_thread: turn.input().provider_thread.id.clone(),
            turn: turn.id.clone(),
            run_ordinal: turn.input().run_ordinal,
            status: terminal,
            disposition: Disposition::Reusable,
            prompt_dropped,
            retained_requests: None,
        });

        turn.ended = true;
        turn.completed = completed;
        turn.unanswered_since = None;
        turn.interrupted = false;
        if let Some(process) = self.process.as_ref().filter(|process| {
            !process.stopping && process.native_thread_id == turn.native_thread_id
        }) {
            let process = process.id;
            self.act(Action::TurnSettled {
                process,
                turn: turn.id.clone(),
                completed,
            });
        }
        self.report_cli_gone();
    }

    /// The thread as the turn leaves it.
    fn finished_thread(
        &mut self,
        turn: &TurnState,
        status: Status,
        result: Option<&talia_claude_cli::Message>,
    ) -> (ProviderThread, bool) {
        let completed = status == Status::Completed;
        let native = &turn.native_thread_id;
        let mut thread = turn.input().provider_thread.clone();
        let owes = self.settle_background(turn, status, result, &mut thread);
        let reason = result.and_then(|message| str_of(&message.raw, "terminal_reason"));
        let works_on = self.has_roster(native)
            || self
                .process
                .as_ref()
                .is_some_and(|process| process.native_thread_id == *native)
                && self.live_process_works();
        if let Some(Some(goal)) = self.goals.get_mut(native)
            && goal.status == OrchestrationV2ProviderGoalStatus::Active
            && turn.goal_checked
            && completed
            && reason.is_none_or(|reason| reason == "completed")
            && !works_on
        {
            *goal = Goal {
                status: OrchestrationV2ProviderGoalStatus::Complete,
                checks: goal.checks,
                ..new_goal(goal.objective.clone())
            };
        }
        let run = u64::try_from(turn.input().run_ordinal).unwrap_or(0);
        thread.provider_session_id = Some(self.config.session.id.clone());
        // A stopped turn that wrote to the transcript moved past a pinned head.
        if completed || turn.cursor.is_some() {
            thread.native_conversation_head_ref = None;
        }
        if let Some(goal) = self.goals.get(native) {
            (*thread.goal).clone_from(goal);
        }
        thread.first_run_ordinal = thread.first_run_ordinal.or(Some(run));
        thread.last_run_ordinal = Some(run);
        thread.status = if completed {
            OrchestrationV2ProviderThreadStatus::Active
        } else {
            OrchestrationV2ProviderThreadStatus::Idle
        };
        thread.updated_at = self.now;
        (thread, owes)
    }

    /// The CLI of `closed` is gone: `finalizeActiveTurnAfterQueryExit`.
    pub(crate) fn end_closed_process(
        &mut self,
        closed: Process,
        turn: &mut Option<Box<TurnState>>,
        failure: Option<ProcessFailure>,
    ) {
        if let Some(turn) = turn.as_mut().filter(|turn| turn.process == closed.id) {
            turn.last_echo = Some(closed.echo);
        }
        let own = turn
            .as_mut()
            .filter(|turn| !turn.ended && Some(&turn.id) == closed.last_turn.as_ref());
        let interrupted = closed.stopping || own.as_ref().is_some_and(|turn| turn.interrupted);
        match own {
            Some(turn) => {
                let mut ending = if interrupted {
                    Ending::new(Status::Interrupted)
                } else {
                    let exit = failure.unwrap_or_default();
                    Ending::failed(
                        NewFailure {
                            message: exit.status.map(|status| format!("{status}.")),
                            known: exit.known_message,
                            code: exit.code,
                            ..NewFailure::new(Class::TransportError)
                        }
                        .build(),
                    )
                };
                ending.prompt_dropped = closed.left_no_session();
                self.finalize(turn, ending);
            }
            None => {
                self.report_cli_gone();
                if closed.last_turn.is_some() {
                    self.reset_background(&closed.native_thread_id, None, !interrupted);
                }
            }
        }
        if let Some(turn) = turn.take_if(|turn| turn.ended) {
            self.keep_ended(turn);
        }
        self.end_subagents_of_closed(&closed, interrupted);
        let status = if closed.stopping {
            Status::Interrupted
        } else {
            Status::Failed
        };
        if let Some(settled) = self.take_settled(&closed.native_thread_id) {
            let calls = std::mem::take(&mut self.subagent_calls).into_values();
            self.end_tool_calls(&settled, calls.collect(), status);
            self.keep_ended(settled);
        }
    }

    /// Fails a turn whose request, or whose last attempt, stayed without an
    /// answer. The process side stops the CLI; its exit ends the turn.
    pub(crate) fn fail_if_silent(&mut self, turn: &mut TurnState) {
        if turn.interrupted || turn.budget_failure.is_some() {
            return;
        }
        let expired =
            |since: Timestamp| self.now.epoch_millis() - since.epoch_millis() >= RETRY_BUDGET_MS;
        let failure = if turn.unanswered_since.is_some_and(expired) {
            NewFailure {
                code: Some("claude_request_unanswered".to_owned()),
                message: Some("Claude sent nothing for 10 minutes. The API or a gateway in front of it is not responding.".to_owned()),
                retryable: Some(false),
                ..NewFailure::new(Class::TransportError)
            }
            .build()
        } else if let Some(retry) = turn.retry.as_ref().filter(|r| expired(r.last_attempt_at)) {
            ProviderFailure {
                retryable: Some(false),
                ..retry.failure.clone()
            }
        } else {
            return;
        };
        turn.budget_failure = Some(failure);
        turn.interrupted = true;
        self.act(Action::StopTurn {
            process: turn.process,
            turn: turn.id.clone(),
        });
    }

    /// Shows a retry as over (`completeProviderRetry`).
    pub(crate) fn complete_retry(&mut self, turn: &mut TurnState) {
        if let Some(retry) = turn.retry.take() {
            let item = failure::retry_item(
                turn,
                retry.ordinal,
                &retry.failure,
                &retry.retry,
                Status::Completed,
                retry.started_at,
                self.now,
            );
            self.emit_item(item);
        }
    }

    fn echo_mode_of(&self, turn: &TurnState) -> Option<EchoMode> {
        self.process
            .as_ref()
            .filter(|process| process.id == turn.process)
            .map(|process| process.echo)
            .or(turn.last_echo)
    }
}

pub(crate) fn new_goal(objective: TrimmedNonEmptyString) -> Goal {
    Goal {
        objective,
        status: OrchestrationV2ProviderGoalStatus::Active,
        resume_on_wake: None,
        tokens_used: None,
        token_budget: None,
        time_used_seconds: None,
        checks: None,
        last_check: None,
    }
}
