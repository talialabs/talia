//! The log, the read tables and the outbox in memory, filled from a recorded
//! state.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::Value;
use talia_kernel::testing::CountingUuids;
use talia_kernel::*;
use talia_model::*;
use talia_prims::ManualClock;
use talia_recovery::Recovery;

use crate::snapshot::{read, records};

pub struct Row {
    pub effect: PendingEffect,
    pub status: EffectStatus,
    pub attempts: u32,
    pub created_at: Timestamp,
}

/// One call to the sink that wrote events or effects.
#[derive(Debug, PartialEq)]
pub struct Written {
    pub command_id: Option<CommandId>,
    pub events: Vec<EventDraft>,
    pub effects: Vec<PendingEffect>,
    /// Types and reason.
    pub cancels: Option<(Vec<String>, String)>,
}

#[derive(Default)]
pub struct State {
    pub threads: BTreeMap<ThreadId, ThreadRecords>,
    pub effects: Vec<Row>,
    pub writes: Vec<Written>,
}

pub struct World {
    pub clock: Arc<ManualClock>,
    pub env: Env,
    to_recover: Vec<ThreadId>,
    settings: Arc<ServerSettings>,
    /// The ids upstream's recovery reads, to answer `recovery_records` with.
    selection: Option<Value>,
    detached: Vec<ProviderSession>,
    pub state: Mutex<State>,
}

fn millis(value: &Value) -> i64 {
    read::<Timestamp>(value).epoch_millis()
}

pub fn effect(id: &Value, command: &Value, thread: &Value, request: Value) -> PendingEffect {
    PendingEffect {
        id: read(id),
        command_id: read(command),
        thread_id: read(thread),
        request: serde_json::from_value(request).expect("an effect's request"),
        available_at: None,
    }
}

pub fn row(row: &Value) -> Row {
    let request = row["payload_json"].as_str().expect("a payload");
    let request = serde_json::from_str(request).expect("the payload is JSON");
    Row {
        effect: effect(
            &row["effect_id"],
            &row["command_id"],
            &row["thread_id"],
            request,
        ),
        status: match row["status"].as_str().expect("a status") {
            "pending" => EffectStatus::Pending,
            "running" => EffectStatus::Running,
            "succeeded" => EffectStatus::Succeeded,
            "failed" => EffectStatus::Failed,
            "cancelled" => EffectStatus::Cancelled,
            other => panic!("effect status {other}"),
        },
        attempts: read(&row["attempt_count"]),
        created_at: read(&row["created_at"]),
    }
}

impl World {
    /// `at` is when recovery ran, `effects` the outbox then.
    pub fn new(case: &Value, threads: &Value, effects: &Value, at: &Value) -> Self {
        let clock = Arc::new(ManualClock::at(millis(at)));
        let threads = threads.as_object().expect("threads").values().map(records);
        let state = State {
            threads: threads.map(|r| (r.thread.id.clone(), r)).collect(),
            effects: effects
                .as_array()
                .expect("effects")
                .iter()
                .map(row)
                .collect(),
            writes: Vec::new(),
        };
        Self {
            env: Env {
                clock: clock.clone(),
                uuids: Arc::new(CountingUuids::default()),
            },
            clock,
            to_recover: state.threads.keys().cloned().collect(),
            settings: Arc::new(read(&case["settings"])),
            selection: None,
            detached: Vec::new(),
            state: Mutex::new(state),
        }
    }

    pub fn of(case: &Value, snapshot: &Value) -> Self {
        let mut world = Self::new(
            case,
            &snapshot["threads"],
            &snapshot["effects"],
            &snapshot["now"],
        );
        world.to_recover = read(&snapshot["toRecover"]);
        world
    }

    /// Answers `recovery_records` instead of leaving it unbuilt.
    pub fn with_selection(mut self, snapshot: &Value) -> Self {
        self.selection = Some(snapshot["recovery"].clone());
        self.detached = read(&snapshot["detached"]);
        self
    }

    pub fn recovery(self: &Arc<Self>) -> Recovery {
        Recovery::new(
            self.env.clone(),
            self.clone(),
            self.clone(),
            self.clone(),
            self.clone(),
        )
    }

    pub fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("no test panicked with the lock")
    }

    pub fn take_writes(&self) -> Vec<Written> {
        std::mem::take(&mut self.state().writes)
    }
}

/// The records of upstream's own selection, in its order.
fn select(all: &ThreadRecords, ids: &Value) -> ThreadRecords {
    let mut selected = ThreadRecords::of(all.thread.clone());
    macro_rules! select {
        ($($list:ident = $name:literal),* $(,)?) => { $(
            for id in ids[$name].as_array().expect("ids") {
                let mut records = all.$list.iter();
                let found = records.find(|r| serde_json::to_value(r).expect("JSON")["id"] == *id);
                selected.$list.extend(found.cloned());
            }
        )* };
    }
    select!(
        runs = "runs",
        attempts = "attempts",
        nodes = "nodes",
        subagents = "subagents",
        provider_sessions = "providerSessions",
        provider_threads = "providerThreads",
        provider_turns = "providerTurns",
        runtime_requests = "runtimeRequests",
        messages = "messages",
        turn_items = "turnItems",
    );
    selected
}

fn json(value: &impl serde::Serialize) -> Value {
    serde_json::to_value(value).expect("JSON")
}

fn wanted<T: PartialEq>(list: &Option<Vec<T>>, value: &T) -> bool {
    list.as_ref().is_none_or(|list| list.contains(value))
}

impl State {
    fn apply(&mut self, event: &EventDraft) {
        macro_rules! upsert {
            ($list:ident, $record:expr) => {{
                // A session or an agent's conversation can belong to several threads.
                for records in self.threads.values_mut() {
                    let mut stored = records.$list.iter_mut();
                    if let Some(old) = stored.find(|old| old.id == $record.id) {
                        *old = $record.as_ref().clone();
                    }
                }
            }};
        }
        let id = event.thread_id.clone();
        match &event.body {
            EventBody::RunUpdated(run) => upsert!(runs, run),
            EventBody::RunAttemptUpdated(attempt) => upsert!(attempts, attempt),
            EventBody::NodeUpdated(node) => upsert!(nodes, node),
            EventBody::SubagentUpdated(task) => upsert!(subagents, task),
            EventBody::ProviderSessionUpdated(session) => upsert!(provider_sessions, session),
            EventBody::ProviderThreadUpdated(thread) => upsert!(provider_threads, thread),
            EventBody::ProviderTurnUpdated(turn) => upsert!(provider_turns, turn),
            EventBody::RuntimeRequestUpdated(request) => upsert!(runtime_requests, request),
            EventBody::MessageUpdated(message) => upsert!(messages, message),
            EventBody::ThreadMetadataUpdated(thread) => {
                self.threads.get_mut(&id).expect("a thread").thread = thread.as_ref().clone();
            }
            EventBody::TurnItemUpdated(item) => {
                let items = &mut self.threads.get_mut(&id).expect("a thread").turn_items;
                let item_id = json(item)["id"].clone();
                match items.iter_mut().find(|old| json(*old)["id"] == item_id) {
                    Some(old) => *old = item.as_ref().clone(),
                    None => items.push(item.as_ref().clone()),
                }
            }
            EventBody::RunBackgroundWorkCancelled(lost) => {
                let runs = &mut self.threads.get_mut(&id).expect("a thread").runs;
                let run = runs.iter_mut().find(|run| run.id == lost.run_id);
                run.expect("the run").restart_cancelled_background_work =
                    Some(Some(lost.restart_cancelled_background_work.clone()));
            }
            other => panic!("recovery wrote {}", other.kind()),
        }
    }

    /// One transaction. Returns how many effects it cancelled.
    fn write(
        &mut self,
        now: Timestamp,
        command_id: Option<CommandId>,
        thread_id: Option<&ThreadId>,
        events: Vec<Event>,
        effects: Vec<PendingEffect>,
        cancel: Option<CancelEffects>,
    ) -> usize {
        for event in &events {
            self.apply(event);
        }
        let mut cancelled = 0;
        if let Some(cancel) = &cancel {
            for row in &mut self.effects {
                let thread = &row.effect.thread_id;
                if (Some(thread) == thread_id || cancel.thread_ids.contains(thread))
                    && matches!(row.status, EffectStatus::Pending | EffectStatus::Running)
                    && cancel.kinds.contains(&row.effect.request.kind())
                {
                    row.status = EffectStatus::Cancelled;
                    cancelled += 1;
                }
            }
        }
        for effect in &effects {
            if !self.effects.iter().any(|row| row.effect.id == effect.id) {
                self.effects.push(Row {
                    effect: effect.clone(),
                    status: EffectStatus::Pending,
                    attempts: 0,
                    created_at: now,
                });
            }
        }
        if !events.is_empty() || !effects.is_empty() {
            self.writes.push(Written {
                command_id,
                events: events.into_iter().map(|event| event.draft).collect(),
                effects,
                cancels: cancel.map(|cancel| {
                    let mut kinds: Vec<String> =
                        cancel.kinds.iter().map(|kind| (*kind).to_owned()).collect();
                    kinds.sort();
                    (kinds, cancel.reason)
                }),
            });
        }
        cancelled
    }
}

#[async_trait]
impl Reads for World {
    async fn find_thread(&self, _: &ThreadId) -> Result<Option<Thread>, ReadError> {
        Err(ReadError::NotBuilt("find_thread"))
    }

    async fn thread_records(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        let state = self.state();
        let mut records = state
            .threads
            .get(thread_id)
            .ok_or_else(|| ReadError::NotFound(thread_id.clone()))?
            .clone();
        macro_rules! drop_unasked {
            ($($field:ident => $list:ident),* $(,)?) => {
                $(if !fields.contains(&RecordField::$field) { records.$list.clear(); })*
            };
        }
        drop_unasked!(
            Runs => runs, Attempts => attempts, Nodes => nodes, Subagents => subagents,
            ProviderSessions => provider_sessions, ProviderThreads => provider_threads,
            ProviderTurns => provider_turns, RuntimeRequests => runtime_requests,
            Messages => messages, TurnItems => turn_items,
        );
        records
            .messages
            .retain(|m| wanted(&filter.message_ids, &m.id));
        records
            .subagents
            .retain(|s| wanted(&filter.subagent_ids, &s.id));
        records.provider_turns.retain(|turn| {
            let ids = filter.provider_turn_attempt_ids.as_ref();
            ids.is_none_or(|ids| {
                turn.run_attempt_id
                    .as_ref()
                    .is_some_and(|a| ids.contains(a))
            })
        });
        records.turn_items.retain(|item| {
            let item = json(item);
            let is_in = |list: &Option<Vec<&str>>, key: &str| {
                wanted(list, &item[key].as_str().expect("text"))
            };
            is_in(&filter.turn_item_types, "type")
                && is_in(&filter.turn_item_statuses, "status")
                && wanted(&filter.turn_item_run_ids, &read(&item["runId"]))
        });
        let unknown = RecordFilter {
            message_ids: None,
            subagent_ids: None,
            provider_turn_attempt_ids: None,
            turn_item_types: None,
            turn_item_statuses: None,
            turn_item_run_ids: None,
            ..filter
        };
        assert_eq!(unknown, RecordFilter::default(), "a filter without a fake");
        Ok(records)
    }

    async fn turn_item(&self, _: &ThreadId, _: &TurnItemId) -> Result<Option<TurnItem>, ReadError> {
        Err(ReadError::NotBuilt("turn_item"))
    }

    async fn threads_to_recover(&self) -> Result<Vec<ThreadId>, ReadError> {
        Ok(self.to_recover.clone())
    }

    async fn recovery_records(&self, thread_id: &ThreadId) -> Result<ThreadRecords, ReadError> {
        match &self.selection {
            None => Err(ReadError::NotBuilt("recovery_records")),
            Some(ids) => {
                let state = self.state();
                let mut all = state.threads[thread_id].clone();
                all.provider_sessions.extend(self.detached.iter().cloned());
                Ok(select(&all, &ids[thread_id.as_str()]))
            }
        }
    }

    async fn command_effects(
        &self,
        command_id: &CommandId,
    ) -> Result<Vec<StoredEffect>, ReadError> {
        let state = self.state();
        let rows = state.effects.iter();
        let rows = rows.filter(|row| &row.effect.command_id == command_id);
        Ok(rows.map(stored).collect())
    }

    async fn stored_effect(&self, effect_id: &str) -> Result<Option<StoredEffect>, ReadError> {
        let state = self.state();
        let row = state.effects.iter().find(|row| row.effect.id == effect_id);
        Ok(row.map(stored))
    }
}

fn stored(row: &Row) -> StoredEffect {
    StoredEffect {
        id: row.effect.id.clone(),
        thread_id: row.effect.thread_id.clone(),
        request: row.effect.request.clone(),
        status: row.status,
        attempts: row.attempts,
        created_at: row.created_at,
    }
}

#[async_trait]
impl EventSink for World {
    async fn commit_command(&self, commit: CommandCommit) -> Result<Committed, SinkError> {
        assert_eq!(commit.command_type, "provider-runtime.reconcile");
        let now = self.env.now();
        assert_eq!(commit.accepted_at, now);
        let cancelled_effects = self.state().write(
            now,
            Some(commit.command_id.clone()),
            Some(&commit.thread_id),
            commit.events,
            commit.effects,
            commit.cancel_effects,
        );
        Ok(Committed {
            receipt: CommandReceipt {
                command_id: commit.command_id,
                thread_id: commit.thread_id,
                command_type: commit.command_type.into(),
                accepted_at: now,
                result_sequence: 0,
                status: ReceiptStatus::Accepted,
                error: None,
            },
            events: Vec::new(),
            committed: true,
            cancelled_effects,
        })
    }

    async fn commit_rejected(&self, _: RejectedCommand) -> Result<CommandReceipt, SinkError> {
        unreachable!("recovery rejects nothing")
    }

    async fn write(&self, write: Write) -> Result<talia_kernel::Written, SinkError> {
        let now = self.env.now();
        self.state().write(
            now,
            write.command_id,
            None,
            write.events,
            write.effects,
            write.cancel_effects,
        );
        Ok(talia_kernel::Written {
            committed: true,
            events: Vec::new(),
        })
    }

    async fn receipt(&self, _: &CommandId) -> Result<Option<CommandReceipt>, SinkError> {
        Ok(None)
    }

    async fn latest_sequence(&self, _: Option<&ThreadId>) -> Result<i64, SinkError> {
        Ok(0)
    }

    fn subscribe(&self, _: Subscription) -> EventStream {
        unreachable!("recovery follows nothing")
    }
}

#[async_trait]
impl Outbox for World {
    async fn claim_next(&self, _: Lane, _: &str) -> Result<Option<ClaimedEffect>, SinkError> {
        unreachable!("recovery runs before the workers")
    }
    async fn next_due(&self, _: Lane) -> Result<Option<Timestamp>, SinkError> {
        Ok(None)
    }
    async fn wait_available(&self, _: Lane) {}
    async fn succeed(&self, _: &str, _: &str) -> Result<bool, SinkError> {
        Ok(false)
    }
    async fn retry(&self, _: &str, _: &str, _: &str, _: u64) -> Result<bool, SinkError> {
        Ok(false)
    }
    async fn fail(&self, _: &str, _: &str, _: &str) -> Result<bool, SinkError> {
        Ok(false)
    }
    /// `EffectOutbox.ts`, `reconcileAfterProcessLoss`.
    async fn reconcile_after_process_loss(&self) -> Result<(usize, usize), SinkError> {
        let (mut requeued, mut cancelled) = (0, 0);
        for row in &mut self.state().effects {
            let open = matches!(row.status, EffectStatus::Pending | EffectStatus::Running);
            if !EffectRequest::is_replay_safe(row.effect.request.kind()) {
                if open {
                    row.status = EffectStatus::Cancelled;
                    cancelled += 1;
                }
            } else if row.status == EffectStatus::Running {
                row.status = EffectStatus::Pending;
                requeued += 1;
            }
        }
        Ok((requeued, cancelled))
    }
}

impl SettingsReader for World {
    fn current(&self) -> Arc<ServerSettings> {
        self.settings.clone()
    }
}
