//! A Stop, and the commands a turn leaves running.

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_model::ProviderThreadId;
use talia_prims::clock::timeout;
use talia_provider::InterruptTurn;

use super::{Failed, Shared, TEN_SECONDS};
use crate::adapter::protocol;
use crate::events::StopTarget;

/// Native threads and processes.
type Ended = HashSet<(String, String)>;

impl Shared {
    /// `interruptTurn`. `false` when Codex did not confirm it in time; the
    /// turn then stays open, and whatever ends it later finishes the Stop.
    pub(super) async fn interrupt(self: &Arc<Self>, input: &InterruptTurn) -> Result<bool, Failed> {
        let restart = input.request_runtime_restart;
        let targets = self.lock().events.stopping(
            &input.provider_turn_id,
            &input.provider_thread.id,
            restart,
        );
        if targets.is_empty() {
            if restart {
                return Ok(true);
            }
            return Err(protocol(format!(
                "Provider turn {} is not active and cannot be interrupted.",
                input.provider_turn_id
            ))
            .into());
        }
        let mut turns = Vec::new();
        match self.stop(targets, &mut turns).await {
            Ok(true) => {
                self.update(|state, now| state.events.stopped(&turns, now));
                Ok(true)
            }
            Ok(false) => {
                let shared = Arc::clone(self);
                tokio::spawn(async move { shared.stop_later(&turns).await });
                Ok(false)
            }
            Err(error) => {
                self.lock().events.stop_over(&turns);
                Err(error)
            }
        }
    }

    /// `turns` takes the turns it stops, also those of subagents that start
    /// meanwhile.
    async fn stop(
        &self,
        mut targets: Vec<StopTarget>,
        turns: &mut Vec<String>,
    ) -> Result<bool, Failed> {
        let own = targets.iter().filter(|target| !target.child);
        let own: Vec<String> = own.map(|target| target.turn.clone()).collect();
        let mut processes = Ended::new();
        while !targets.is_empty() {
            turns.extend(targets.iter().map(|target| target.turn.clone()));
            self.interrupt_turns(&targets).await?;
            let (_, ended) = tokio::join!(
                self.end_processes(turns, &mut processes),
                self.until(TEN_SECONDS, |state| !state.events.is_running(turns)),
            );
            // A subagent that does not end is given up; the turn itself is not.
            if !ended && self.lock().events.is_running(&own) {
                tracing::warn!("Codex did not confirm a Stop in time");
                return Ok(false);
            }
            targets = self.lock().events.stopping_children(turns);
        }
        self.end_processes(turns, &mut processes).await?;
        Ok(true)
    }

    async fn interrupt_turns(&self, targets: &[StopTarget]) -> Result<(), Failed> {
        for target in targets.iter().filter(|target| target.active) {
            let turn = std::slice::from_ref(&target.turn);
            if target.queued {
                // Codex refuses to interrupt what it has not begun.
                self.becomes(|state| !state.events.is_queued(&target.turn))
                    .await;
            }
            if !self.lock().events.is_running(turn) {
                continue;
            }
            let params = json!({ "threadId": target.native_thread, "turnId": target.turn });
            if target.queued {
                // The end of the turn is the answer that counts.
                let _ = self.ask("turn/interrupt", Some(params)).await;
            } else {
                self.client.request("turn/interrupt", Some(params)).await?;
            }
        }
        Ok(())
    }

    /// Stops the subagents of a thread, which would go on working in files
    /// that an undo restored.
    pub(super) async fn stop_children(
        self: &Arc<Self>,
        thread: &ProviderThreadId,
    ) -> Result<(), Failed> {
        loop {
            let targets = self.lock().events.stopping_children_of(thread);
            if targets.is_empty() {
                return Ok(());
            }
            let turns: Vec<String> = targets.iter().map(|it| it.turn.clone()).collect();
            let clock = &self.adapter.host.env.clock;
            let told = async {
                for target in &targets {
                    let params = json!({ "threadId": target.native_thread, "turnId": target.turn });
                    let answer = self.client.request("turn/interrupt", Some(params)).await;
                    // Codex refuses when the turn ended on its own meanwhile.
                    if let Err(error) = answer
                        && self.lock().events.is_active(&target.turn)
                    {
                        return Err(Failed::from(error));
                    }
                }
                self.end_processes(&turns, &mut Ended::new()).await
            };
            let told = timeout(&**clock, TEN_SECONDS, told).await.unwrap_or_else(|| {
                Err(Failed::Refused(
                    "Codex did not confirm stopping the thread's running subagents within 10 seconds; rollback was not applied."
                        .to_owned(),
                ))
            });
            if let Err(error) = told {
                self.lock().events.stop_over(&turns);
                return Err(error);
            }
            self.update(|state, now| state.events.stopped(&turns, now));
        }
    }

    async fn stop_later(self: Arc<Self>, turns: &[String]) {
        tokio::select! {
            () = self.ended.cancelled() => return,
            () = self.becomes(|state| !state.events.is_running(turns)) => {}
        }
        match self.end_processes(turns, &mut Ended::new()).await {
            Ok(()) => self.update(|state, now| state.events.stopped(turns, now)),
            Err(error) => {
                tracing::warn!(%error, "a late Stop left something running");
                self.lock().events.stop_over(turns);
            }
        }
    }

    /// Ends the commands of these turns, which outlive the interrupt. `ended`
    /// are those that did already.
    async fn end_processes(&self, turns: &[String], ended: &mut Ended) -> Result<(), Failed> {
        let processes = self.lock().events.processes(turns);
        let mut failed = Ok(());
        for (thread, process) in processes {
            if ended.contains(&(thread.clone(), process.clone())) {
                continue;
            }
            match self.end_process(&thread, &process).await {
                Ok(()) => {
                    ended.insert((thread, process));
                }
                Err(error) => failed = Err(error),
            }
        }
        failed
    }

    /// `terminateBackgroundTerminal`.
    async fn end_process(&self, thread: &str, process: &str) -> Result<(), Failed> {
        let params = json!({ "threadId": thread, "processId": process });
        let answer = self
            .ask("thread/backgroundTerminals/terminate", Some(params))
            .await;
        match answer {
            Ok(answer) if answer["terminated"] == true => Ok(()),
            Ok(_) => {
                let live = self.processes_of(thread).await?;
                if live.iter().any(|it| it == process) {
                    return Err(protocol(format!(
                        "Codex background terminal {process} remained active after termination."
                    ))
                    .into());
                }
                Ok(())
            }
            Err(error) if error.is_thread_not_found() => Ok(()),
            // Its commands ended with it.
            Err(_) if self.client.is_ended() => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// The commands Codex still runs in a thread.
    async fn processes_of(&self, thread: &str) -> Result<Vec<String>, Failed> {
        let mut processes = Vec::new();
        let mut cursor = Value::Null;
        loop {
            let mut params = json!({ "threadId": thread });
            if !cursor.is_null() {
                params["cursor"] = cursor;
            }
            let page = self
                .ask("thread/backgroundTerminals/list", Some(params))
                .await?;
            let terminals = page["data"].as_array().into_iter().flatten();
            processes
                .extend(terminals.filter_map(|it| it["processId"].as_str().map(str::to_owned)));
            cursor = page["nextCursor"].clone();
            if cursor.is_null() {
                return Ok(processes);
            }
        }
    }

    /// `settleExitedCommandItems`, for a turn that ended.
    pub(super) async fn settle_commands(self: Arc<Self>, thread: &str, turn: &str) {
        let live = match self.processes_of(thread).await {
            Ok(live) => live,
            Err(error) if error.is_thread_not_found() => Vec::new(),
            Err(error) => {
                tracing::warn!(%error, "Codex did not list its commands");
                return;
            }
        };
        self.update(|state, now| state.events.settle_commands(turn, &live, now));
    }
}
