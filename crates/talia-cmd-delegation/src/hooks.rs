//! What makes a parent hear of its child: the kernel's hooks, and the events that
//! no other crate reacts to (`Orchestrator.ts:19937-20033`, `20174-20310`).

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use async_trait::async_trait;
use talia_contracts::OrchestrationV2CommandMessageDispatch as MessageCommand;
use talia_contracts::OrchestrationV2CommandThreadUserInputDismiss as Dismiss;
use talia_contracts::OrchestrationV2PendingBackgroundTask as PendingTask;
use talia_kernel::{
    Cause, Decide, DelegationHooks, DispatchError, MissedEnd, Reactor, ThreadGuard,
};
use talia_model::*;
use talia_prims::random::SystemRandom;
use talia_rules::{self as rules, WorkStatus};

use crate::Delegation;
use crate::complete::{After, News, parent_of};
use crate::progress::is_held;
use crate::support::{lock, value};

/// The tasks of an agent process that keep its thread from being done, for each
/// process that has some.
pub(crate) type Rosters = HashMap<ProviderThreadId, HashSet<String>>;

const FIRST_RETRY: Duration = Duration::from_secs(1);

impl Delegation {
    /// `syncDelegatedParentTask`. The caller holds no lock.
    async fn sync_parent(
        &self,
        child_id: &ThreadId,
        ended: Option<&RunId>,
        is_retry: bool,
    ) -> Result<(), DispatchError> {
        let Some(child) = self.child(child_id).await? else {
            return Ok(());
        };
        let Some((parent_id, _)) = parent_of(&child) else {
            return Ok(());
        };
        let after = {
            let _lock = { self.services().dispatcher.get() }
                .lock_thread(parent_id)
                .await;
            if is_retry {
                // What failed may have stored the result before it offered the wake.
                self.offer_for_child(parent_id, child_id).await?;
            }
            let news = News {
                run: ended,
                ..News::default()
            };
            self.finalize(child_id, news).await?
        };
        self.dismiss(child_id, after).await;
        Ok(())
    }

    /// The questions a finished task leaves. The caller holds no lock.
    pub(crate) async fn dismiss(&self, child_id: &ThreadId, after: After) {
        for request_id in after.questions {
            let id = format!("command:system:delegated-task-question:{request_id}");
            let dismiss = ClientCommand::ThreadUserInputDismiss(Dismiss {
                r#type: Default::default(),
                command_id: CommandId::new(id).expect("the id has a prefix"),
                thread_id: child_id.clone(),
                request_id,
            });
            if let Err(error) = self.dispatch(dismiss.into()).await {
                tracing::warn!(
                    thread_id = %child_id,
                    error = &error as &dyn std::error::Error,
                    "failed to dismiss a question of a finished delegated task"
                );
            }
        }
    }

    /// A nested subagent of the agent's own can have events and no thread here.
    pub(crate) async fn child(
        &self,
        thread_id: &ThreadId,
    ) -> Result<Option<Thread>, DispatchError> {
        let found = self.services().reads.get().find_thread(thread_id).await;
        found.map_err(|error| crate::support::projection(thread_id, error))
    }

    /// Only this tells a parent about its child before a restart, so a failure is
    /// tried again for an hour.
    pub(crate) async fn update_parent(&self, child_id: &ThreadId, ended: Option<&RunId>) {
        let Err(error) = self.sync_parent(child_id, ended, false).await else {
            return;
        };
        tracing::warn!(
            thread_id = %child_id,
            error = &error as &dyn std::error::Error,
            "failed to update a delegated task for its parent; trying again"
        );
        let delegation = self.clone();
        let (child_id, ended) = (child_id.clone(), ended.cloned());
        tokio::spawn(async move {
            let clock = delegation.services().env.get().clock.clone();
            clock.sleep(FIRST_RETRY).await;
            let schedule = rules::parent_task_sync_retry();
            let result = talia_prims::schedule::retry(
                &schedule,
                clock.as_ref(),
                &SystemRandom,
                |_: &DispatchError| true,
                || delegation.sync_parent(&child_id, ended.as_ref(), true),
            );
            if let Err(error) = result.await {
                tracing::warn!(
                    thread_id = %child_id,
                    error = &error as &dyn std::error::Error,
                    "failed to update a delegated task for its parent"
                );
            }
        });
    }
}

#[async_trait]
impl DelegationHooks for Delegation {
    async fn child_run_ended(&self, child: &ThreadId, run: &Run) -> Result<(), DispatchError> {
        self.update_parent(child, Some(&run.id)).await;
        Ok(())
    }

    fn settles_child_work(&self, event: &StoredEvent) -> bool {
        match &event.event.body {
            // A child whose run ended before its background work has no result yet.
            EventBody::SubagentUpdated(task) => !task.status.is_work_active(),
            EventBody::ProviderThreadUpdated(thread) => self.lost_holding_task(thread),
            _ => false,
        }
    }

    async fn child_work_settled(&self, child: &ThreadId) -> Result<(), DispatchError> {
        self.update_parent(child, None).await;
        Ok(())
    }

    async fn run_ended(&self, run: &Run) -> Result<(), DispatchError> {
        let dispatcher = self.services().dispatcher.get();
        let lock = dispatcher.lock_thread(&run.thread_id).await;
        self.wake_ended(&lock, &run.id).await
    }

    async fn parent_stopped(
        &self,
        cx: &mut Decide<'_>,
        command: &Command,
    ) -> Result<(), DispatchError> {
        crate::disposal::parent_stopped(cx, command).await
    }

    async fn wake_deleted(
        &self,
        cx: &mut Decide<'_>,
        run: &RunId,
        tasks: &[Subagent],
        carried: &[NodeId],
    ) -> Result<Vec<NodeId>, DispatchError> {
        crate::share::hand_on(cx, run, tasks, carried, None).await
    }

    async fn message_sent(
        &self,
        cx: &mut Decide<'_>,
        command: &Command,
        message: &MessageCommand,
    ) -> Result<(), DispatchError> {
        crate::followup::message_sent(self.services(), cx, command, message).await
    }

    async fn wake_landed(
        &self,
        cx: &mut Decide<'_>,
        command: &Command,
        message_id: &MessageId,
    ) -> Result<(), DispatchError> {
        crate::wake::landed(cx, command, message_id).await
    }

    async fn recover(
        &self,
        thread_id: &ThreadId,
        missed: MissedEnd<'_>,
    ) -> Result<(), DispatchError> {
        self.recover_thread(thread_id, missed).await
    }

    async fn offer_deliveries(&self, lock: &ThreadGuard) -> Result<(), DispatchError> {
        self.offer_all(lock.thread_id()).await
    }
}

#[async_trait]
impl Reactor for Delegation {
    fn name(&self) -> &'static str {
        "delegation"
    }

    /// The end of a run comes from the queue, which reacts to it first; what
    /// settles a child's other work comes from it too, behind that.
    fn wants(&self, event: &StoredEvent) -> bool {
        match &event.event.body {
            EventBody::RunUpdated(run) => match run.status {
                // Stop holds a queued run, which can leave the parent's task settled.
                RunStatus::Queued if is_held(run) => true,
                RunStatus::Queued | RunStatus::Starting | RunStatus::Waiting => {
                    let repaired = { event.command_id.as_ref() }
                        .is_some_and(|id| id.as_str().starts_with("command:runtime-reconcile:"));
                    !repaired && value(&run.delegated_task_id).is_some()
                }
                _ => false,
            },
            _ => false,
        }
    }

    async fn handle(&self, event: &StoredEvent) -> Result<(), Cause> {
        let ended = match &event.event.body {
            EventBody::RunUpdated(run) => Some(&run.id),
            _ => None,
        };
        self.update_parent(&event.event.thread_id, ended).await;
        Ok(())
    }
}

impl Delegation {
    /// Whether a task that held the thread left the roster. One that leaves can be
    /// a single follow-up's.
    fn lost_holding_task(&self, thread: &ProviderThread) -> bool {
        let holds = |task: &&PendingTask| {
            rules::background_work_holds_completion(std::slice::from_ref(*task))
        };
        let holding: HashSet<String> = { crate::progress::pending_tasks(thread).iter() }
            .filter(holds)
            .map(|task| crate::progress::pending_task_id(task).to_owned())
            .collect();
        let mut rosters = lock(self.rosters());
        let before = rosters.remove(&thread.id);
        let lost = before.is_some_and(|before| !before.is_subset(&holding));
        if !holding.is_empty() {
            rosters.insert(thread.id.clone(), holding);
        }
        lost
    }
}
