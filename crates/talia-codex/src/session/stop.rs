//! A Stop, and the commands a turn leaves running.

use std::collections::HashSet;
use std::sync::Arc;

use futures_util::future::join_all;
use serde_json::{Value, json};
use talia_model::ProviderThreadId;
use talia_prims::clock::timeout;
use talia_provider::InterruptTurn;

use super::{Failed, Shared, TEN_SECONDS};
use crate::adapter::protocol;
use crate::events::StopTarget;

/// Native threads and processes.
type Ended = HashSet<(String, String)>;

/// A Stop at work. Its turns are marked until it is over: one that is dropped
/// half way goes on by itself.
struct Stop {
    shared: Arc<Shared>,
    targets: Vec<StopTarget>,
    /// The turns of the run that was to be stopped. Every subagent below goes
    /// with them.
    roots: Vec<String>,
    /// All turns it ends, so far.
    turns: Vec<String>,
    /// Those that were over before it and left something running.
    left: Vec<String>,
    /// Those Codex was asked to interrupt.
    told: HashSet<String>,
    ended: Ended,
    /// Codex has not begun the turn, and refuses to interrupt it until then.
    queued: bool,
    /// An earlier Stop of the same turns is still at work.
    joined: bool,
    /// Nobody waits for it any more.
    late: bool,
    over: bool,
}

impl Drop for Stop {
    fn drop(&mut self) {
        if self.over {
            return;
        }
        if self.late {
            self.shared.lock().events.stop_over(&self.turns);
        } else {
            self.hand_over();
        }
    }
}

impl Stop {
    fn new(shared: &Arc<Shared>, roots: Vec<String>, targets: Vec<StopTarget>) -> Self {
        Self {
            shared: Arc::clone(shared),
            roots,
            turns: targets.iter().map(|it| it.turn.clone()).collect(),
            left: { targets.iter().filter(|it| !it.active) }
                .map(|it| it.turn.clone())
                .collect(),
            told: HashSet::new(),
            ended: Ended::new(),
            queued: targets.iter().any(|it| it.queued),
            joined: targets.iter().any(|it| it.joined),
            late: false,
            over: false,
            targets,
        }
    }

    /// `false` when Codex did not confirm it in time; the turn then stays open,
    /// and whatever ends it later finishes the Stop.
    async fn run(mut self) -> Result<bool, Failed> {
        if let Err(error) = self.tell().await {
            self.give_up().await;
            return Err(error);
        }
        let shared = Arc::clone(&self.shared);
        let (_, confirmed) = tokio::join!(
            shared.end_processes(&self.turns, &mut self.ended),
            shared.until(TEN_SECONDS, |state| !state.events.is_running(&self.turns)),
        );
        // A subagent that does not end is given up; the turn itself is not.
        if !confirmed && self.has_running_root() {
            tracing::warn!("Codex did not confirm a Stop in time");
            self.hand_over();
            return Ok(false);
        }
        if let Err(error) = self.settle().await {
            self.give_up().await;
            return Err(error);
        }
        Ok(true)
    }

    fn has_running_root(&self) -> bool {
        self.shared.lock().events.is_running(&self.roots)
    }

    /// Every turn hears of the Stop, also when Codex refuses one of them. The
    /// first refusal counts.
    async fn tell(&mut self) -> Result<(), Failed> {
        let targets = std::mem::take(&mut self.targets);
        let targets: Vec<StopTarget> = targets.into_iter().filter(|it| it.active).collect();
        let shared = Arc::clone(&self.shared);
        if self.queued {
            // What runs already is not to wait for what has not begun.
            self.told.extend(targets.iter().map(|it| it.turn.clone()));
            let told = join_all(targets.iter().map(|it| shared.tell(it, true)));
            let processes = shared.end_processes(&self.turns, &mut self.ended);
            let (told, _) = tokio::join!(told, processes);
            return told.into_iter().collect();
        }
        let mut refused = Ok(());
        for target in &targets {
            self.told.insert(target.turn.clone());
            let told = shared.tell(target, false).await;
            refused = refused.and(told);
        }
        refused
    }

    /// Subagents that started meanwhile, or that nobody told yet.
    async fn tell_late(&mut self) -> Result<(), Failed> {
        let late = {
            let mut state = self.shared.lock();
            state.events.stopping_late(&self.roots, &self.told)
        };
        for target in &late {
            self.told.insert(target.turn.clone());
            if !self.turns.contains(&target.turn) {
                self.turns.push(target.turn.clone());
            }
        }
        let clock = &self.shared.adapter.host.env.clock;
        let told = join_all(late.iter().map(|it| self.shared.tell(it, false)));
        match timeout(&**clock, TEN_SECONDS, told).await {
            Some(told) => told.into_iter().collect(),
            None => {
                tracing::warn!("Codex did not answer a Stop of subagents in time");
                Ok(())
            }
        }
    }

    /// `finalizeRemainingInterruptLineage`: ends here what Codex did not end.
    async fn close(&mut self) {
        loop {
            if let Err(error) = self.tell_late().await {
                tracing::warn!(%error, "Codex refused to stop a subagent");
            }
            let left = self.shared.lock().events.at_work(&self.roots);
            if left.is_empty() {
                return;
            }
            self.shared
                .update(|state, now| state.events.closed(&left, now));
        }
    }

    /// `settleInterruptedLineage`.
    async fn settle(&mut self) -> Result<(), Failed> {
        self.tell_late().await?;
        self.close().await;
        self.shared
            .end_processes(&self.turns, &mut self.ended)
            .await?;
        self.finish();
        Ok(())
    }

    fn finish(&mut self) {
        self.over = true;
        self.shared
            .update(|state, now| state.events.stopped(&self.turns, now));
    }

    /// After a refusal: nothing below the turn may go on unseen. What an
    /// earlier turn left still runs and stays open, for the next Stop.
    async fn give_up(&mut self) {
        if (self.joined || self.queued) && self.has_running_root() {
            self.hand_over();
            return;
        }
        self.close().await;
        self.turns.retain(|turn| !self.left.contains(turn));
        self.shared.lock().events.stop_over(&self.left);
        let ended = { self.shared.end_processes(&self.turns, &mut self.ended) }.await;
        if let Err(error) = ended {
            tracing::warn!(%error, "a Stop left something running");
        }
        self.finish();
    }

    /// `deferToActiveRoots`: the rest is done once Codex ends the turn.
    fn hand_over(&mut self) {
        self.over = true;
        let rest = Self {
            shared: Arc::clone(&self.shared),
            targets: Vec::new(),
            roots: std::mem::take(&mut self.roots),
            turns: std::mem::take(&mut self.turns),
            left: std::mem::take(&mut self.left),
            told: std::mem::take(&mut self.told),
            ended: std::mem::take(&mut self.ended),
            queued: self.queued,
            joined: self.joined,
            late: true,
            over: false,
        };
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(rest.later());
        }
    }

    async fn later(mut self) {
        // Subagents the Stop did not come to are not to wait for the turn.
        if let Err(error) = self.tell_late().await {
            tracing::warn!(%error, "Codex refused to stop a subagent");
        }
        let shared = Arc::clone(&self.shared);
        shared
            .while_open(|state| !state.events.is_running(&self.roots))
            .await;
        if shared.ended.is_cancelled() {
            return;
        }
        if let Err(error) = self.settle().await {
            tracing::warn!(%error, "a late Stop left something running");
            self.close().await;
            self.finish();
        }
    }
}

/// The turns an undo stops, which are marked until it is done with them.
struct Marked<'a> {
    shared: &'a Shared,
    turns: Vec<String>,
}

impl Drop for Marked<'_> {
    fn drop(&mut self) {
        self.shared.lock().events.stop_over(&self.turns);
    }
}

impl Shared {
    /// `interruptTurn`. `false` when Codex did not confirm it in time.
    pub(super) async fn interrupt(self: &Arc<Self>, input: &InterruptTurn) -> Result<bool, Failed> {
        let turn = &input.provider_turn_id;
        let native = super::native_id(&input.provider_thread);
        let (awaits_start, starting) = {
            let events = &self.lock().events;
            (
                events.awaits_start(native, turn),
                events.stop_starting(turn),
            )
        };
        if !awaits_start {
            return self.interrupt_now(input, starting).await;
        }
        // Only the caller stops waiting, and the pause of a goal is part of its
        // ten seconds: Codex is told once it begins the turn.
        let (shared, input) = (Arc::clone(self), input.clone());
        let stop = tokio::spawn(async move { shared.interrupt_now(&input, starting).await });
        let clock = &self.adapter.host.env.clock;
        match timeout(&**clock, TEN_SECONDS, stop).await {
            Some(Ok(stopped)) => stopped,
            Some(Err(error)) => Err(protocol(format!("The Stop broke off: {error}")).into()),
            None => Ok(false),
        }
    }

    /// `starting` are the turns of a run whose next turn Codex has not named.
    async fn interrupt_now(
        self: &Arc<Self>,
        input: &InterruptTurn,
        starting: Option<Vec<String>>,
    ) -> Result<bool, Failed> {
        let native = super::native_id(&input.provider_thread);
        let _stop = native.map(|native| self.stops_goal(native));
        let goal = match native {
            Some(native) => self.pause_for_stop(native, &input.provider_turn_id).await,
            None => (Vec::new(), false),
        };
        let (of_goal, was_held) = goal;
        let mut input = input.clone();
        // A run that only waited for its goal is over by now.
        input.request_runtime_restart |= was_held;
        let restart = input.request_runtime_restart;
        if let Some(run) = starting {
            return self.interrupt_starting(&input, run).await;
        }
        let (roots, targets) = self.lock().events.stopping(
            &input.provider_turn_id,
            &input.provider_thread.id,
            restart,
            &of_goal,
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
        self.stop_all(roots, targets).await
    }

    /// Ends these turns and everything below the `roots`.
    pub(super) async fn stop_all(
        self: &Arc<Self>,
        roots: Vec<String>,
        targets: Vec<StopTarget>,
    ) -> Result<bool, Failed> {
        let stop = Stop::new(self, roots, targets);
        if !stop.queued {
            return stop.run().await;
        }
        // Only the caller stops waiting: Codex is told once it begins the turn.
        let clock = &self.adapter.host.env.clock;
        match timeout(&**clock, TEN_SECONDS, tokio::spawn(stop.run())).await {
            Some(Ok(stopped)) => stopped,
            Some(Err(error)) => Err(protocol(format!("The Stop broke off: {error}")).into()),
            None => Ok(false),
        }
    }

    /// Asks Codex to interrupt a turn. It refuses one that ended on its own
    /// meanwhile, which is as good.
    async fn tell(self: &Arc<Self>, target: &StopTarget, limited: bool) -> Result<(), Failed> {
        let is_active = || self.lock().events.is_active(&target.turn);
        if target.queued {
            self.while_open(|state| !state.events.is_queued(&target.turn))
                .await;
        }
        // Codex has ended a turn that waits for its second try.
        self.update(|state, now| state.events.end_waiting(&target.turn, now));
        if !is_active() {
            return Ok(());
        }
        let params = json!({ "threadId": target.native_thread, "turnId": target.turn });
        let request = self.client.request("turn/interrupt", Some(params));
        let answer = if limited {
            // The end of the turn is the answer that counts.
            let answered = async {
                tokio::select! {
                    answer = request => answer.map(drop),
                    () = self.while_open(|state| !state.events.is_active(&target.turn)) => Ok(()),
                }
            };
            let clock = &self.adapter.host.env.clock;
            { timeout(&**clock, TEN_SECONDS, answered).await }.unwrap_or(Ok(()))
        } else {
            request.await.map(drop)
        };
        match answer {
            Err(error) if is_active() => Err(error.into()),
            _ => Ok(()),
        }
    }

    /// Stops the subagents of a thread, which would go on working in files
    /// that an undo restored.
    pub(super) async fn stop_children(
        self: &Arc<Self>,
        thread: &ProviderThreadId,
    ) -> Result<(), Failed> {
        let mut marked = Marked {
            shared: self,
            turns: Vec::new(),
        };
        loop {
            let targets = self.lock().events.stopping_children_of(thread);
            if targets.is_empty() {
                return Ok(());
            }
            let new = targets.iter().filter(|target| !target.joined);
            marked.turns.extend(new.map(|target| target.turn.clone()));
            let clock = &self.adapter.host.env.clock;
            let told = join_all(targets.iter().map(|target| self.tell(target, false)));
            let Some(told) = timeout(&**clock, TEN_SECONDS, told).await else {
                return Err(Failed::Refused(
                    "Codex did not confirm stopping the thread's running subagents within 10 seconds; rollback was not applied."
                        .to_owned(),
                ));
            };
            told.into_iter().collect::<Result<(), _>>()?;
            let turns: Vec<String> = targets.into_iter().map(|target| target.turn).collect();
            self.end_processes(&turns, &mut Ended::new()).await?;
            self.update(|state, now| state.events.closed(&turns, now));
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
