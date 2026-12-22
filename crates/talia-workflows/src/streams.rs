//! `workflows.subscribe` and `workflows.counts`. Upstream: `WorkflowEngine.ts`,
//! `watch` and `counts`, under the two layers of `WorkflowRuntime.ts`.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use indexmap::IndexMap;
use serde_json::{Value, json};
use talia_app::{RpcError, RpcRequest, RpcSink, Streaming};
use talia_contracts_rpc::{
    WorkflowDefinitionState, WorkflowQuestion, WorkflowRun, WorkflowRunProgress,
    WorkflowRunsSnapshot, WorkflowRunsUnlisted, WorkflowSummary, WorkflowSummaryAsksItem,
};
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::RecvError;

use crate::definitions::{Registered, State};
use crate::error::Error;
use crate::service::{Service, Switch};
use crate::{store, view};

/// A run writes several rows per step; one list answers a burst of them.
const SETTLE: Duration = Duration::from_millis(100);

pub(crate) struct Subscribe(pub(crate) Arc<Service>);
pub(crate) struct Counts(pub(crate) Arc<Service>);

/// The runs that changed since the last look.
#[derive(Default)]
struct Dirty {
    runs: HashSet<String>,
    /// Too many were missed to name them.
    all: bool,
}

impl Dirty {
    fn take(&mut self, received: Result<String, RecvError>) {
        match received {
            Ok(run) => {
                self.runs.insert(run);
            }
            Err(RecvError::Lagged(_)) => self.all = true,
            // The sender lives as long as the service.
            Err(RecvError::Closed) => {}
        }
    }
}

/// The next change, once nothing more has come for a moment.
async fn changed(service: &Service, changes: &mut Receiver<String>, dirty: &mut Dirty) {
    let env = service.ports.env.get();
    dirty.take(changes.recv().await);
    loop {
        tokio::select! {
            () = env.clock.sleep(SETTLE) => return,
            more = changes.recv() => dirty.take(more),
        }
    }
}

fn to_value<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

fn summaries(registered: &Registered) -> Vec<WorkflowSummary> {
    let mut names: Vec<&str> = Vec::new();
    for definition in registered.definitions.iter() {
        if !names.contains(&definition.name.as_str()) {
            names.push(&definition.name);
        }
    }
    names
        .into_iter()
        .filter_map(|name| registered.latest(name))
        .map(|definition| WorkflowSummary {
            name: definition.name.clone(),
            version: view::num_of(&definition.version),
            triggers: definition
                .triggers
                .iter()
                .map(|trigger| trigger.text.clone())
                .collect(),
            asks: (!definition.asks.is_empty()).then(|| {
                Some(
                    definition
                        .asks
                        .iter()
                        .map(|(kind, label)| WorkflowSummaryAsksItem {
                            kind: kind.clone(),
                            label: label.clone(),
                        })
                        .collect(),
                )
            }),
        })
        .collect()
}

/// A whole list, before it is told as what changed.
struct List {
    runs: Vec<WorkflowRun>,
    questions: Vec<WorkflowQuestion>,
    unlisted: Option<WorkflowRunsUnlisted>,
    /// More waiting runs were held than the list may hold: start over.
    whole: bool,
}

/// What a watcher was last sent.
#[derive(Default)]
struct Watcher {
    progress: IndexMap<String, Option<WorkflowRunProgress>>,
    sent: Option<Sent>,
}

struct Sent {
    runs: IndexMap<String, String>,
    questions: IndexMap<String, (String, String, String)>,
}

fn question_key(question: &WorkflowQuestion) -> String {
    let key: Value = vec![question.run_id.clone(), question.name.clone()].into();
    talia_json::stringify(&key)
}

impl Watcher {
    async fn look(
        &mut self,
        service: &Service,
        registered: &Registered,
        dirty: &mut Dirty,
    ) -> Result<List, Error> {
        let sent: Vec<String> = self.progress.keys().cloned().collect();
        if std::mem::take(&mut dirty.all) {
            self.progress.clear();
        }
        for run in dirty.runs.drain() {
            self.progress.shift_remove(&run);
        }
        let held = self.progress.clone();
        let registered = registered.clone();
        let store = service.ports.store.get();
        let (list, progress, cuts) = store
            .read(move |conn| -> Result<_, Error> {
                let mut newest = store::newest(conn)?;
                let mut cuts = view::cut_results(&mut newest);
                let listed: HashSet<&str> = newest.iter().map(|row| row.run_id.as_str()).collect();
                let gone: Vec<String> = sent
                    .into_iter()
                    .filter(|run| !listed.contains(run.as_str()))
                    .collect();
                // A run sent stays while it waits on a person, or its open
                // questions would be told as closed.
                let mut kept = store::waiting_among(conn, &gone)?;
                cuts.extend(view::cut_results(&mut kept));
                let whole = kept.len() > store::WAITING_LISTED;
                let mut rows = newest;
                if !whole {
                    rows.extend(kept);
                }
                let missing: Vec<String> = rows
                    .iter()
                    .filter(|row| !held.contains_key(&row.run_id))
                    .map(|row| row.run_id.clone())
                    .collect();
                let fetched: IndexMap<String, WorkflowRunProgress> =
                    store::progress(conn, &missing)?
                        .into_iter()
                        .map(view::progress)
                        .collect();
                let mut progress = IndexMap::new();
                let runs: Vec<WorkflowRun> = rows
                    .iter()
                    .map(|row| {
                        let mut run = view::run(row, &registered);
                        let known = held
                            .get(&row.run_id)
                            .cloned()
                            .flatten()
                            .or_else(|| fetched.get(&row.run_id).cloned());
                        progress.insert(row.run_id.clone(), known.clone());
                        run.progress = known.map(Some);
                        run
                    })
                    .collect();
                let ids: Vec<String> = rows.iter().map(|row| row.run_id.clone()).collect();
                let questions = view::questions(conn, &store::questions_of(conn, &ids)?)?;
                let (waiting_runs, waiting_questions) = store::waiting_on_person(conn)?;
                let asked: HashSet<&str> = questions
                    .iter()
                    .map(|question| question.run_id.as_str())
                    .collect();
                let listed_waiting = rows
                    .iter()
                    .filter(|row| row.status == "paused" || asked.contains(row.run_id.as_str()))
                    .count();
                // Counted apart from the list, so it can be slightly off.
                let unlisted_runs = waiting_runs.saturating_sub(listed_waiting);
                let unlisted_questions = waiting_questions.saturating_sub(questions.len());
                let unlisted =
                    (unlisted_runs != 0 || unlisted_questions != 0).then(|| WorkflowRunsUnlisted {
                        runs: view::num(i64::try_from(unlisted_runs).unwrap_or(i64::MAX)),
                        questions: view::num(i64::try_from(unlisted_questions).unwrap_or(i64::MAX)),
                    });
                let list = List {
                    runs,
                    questions,
                    unlisted,
                    whole,
                };
                Ok((list, progress, cuts))
            })
            .await?;
        if !cuts.is_empty() {
            store
                .write(move |tx| -> Result<(), talia_store::Error> {
                    store::keep_previews(tx, &cuts)
                })
                .await?;
        }
        self.progress = progress;
        Ok(list)
    }

    /// The message for `list`: whole, or what differs from the one before.
    fn tell(
        &mut self,
        list: List,
        registered: &Registered,
        at: &State,
        changes_only: bool,
    ) -> Value {
        let now = Sent {
            runs: list
                .runs
                .iter()
                .map(|run| (run.run_id.clone(), talia_json::stringify(&to_value(run))))
                .collect(),
            questions: list
                .questions
                .iter()
                .map(|question| {
                    (
                        question_key(question),
                        (
                            question.run_id.clone(),
                            question.name.clone(),
                            talia_json::stringify(&to_value(question)),
                        ),
                    )
                })
                .collect(),
        };
        let message = match &self.sent {
            Some(sent) if changes_only && !list.whole => {
                let mut change = json!({
                    "_tag": "changed",
                    "runs": list
                        .runs
                        .iter()
                        .filter(|run| sent.runs.get(&run.run_id) != now.runs.get(&run.run_id))
                        .map(to_value)
                        .collect::<Vec<_>>(),
                    "removed": sent
                        .runs
                        .keys()
                        .filter(|run| !now.runs.contains_key(*run))
                        .collect::<Vec<_>>(),
                    "questions": list
                        .questions
                        .iter()
                        .filter(|question| {
                            let key = question_key(question);
                            sent.questions.get(&key).map(|held| &held.2)
                                != now.questions.get(&key).map(|held| &held.2)
                        })
                        .map(to_value)
                        .collect::<Vec<_>>(),
                    "closed": sent
                        .questions
                        .iter()
                        .filter(|(key, _)| !now.questions.contains_key(*key))
                        .map(|(_, (run, name, _))| json!({ "runId": run, "name": name }))
                        .collect::<Vec<_>>(),
                });
                if let Some(unlisted) = &list.unlisted {
                    change["unlisted"] = to_value(unlisted);
                }
                change
            }
            _ => to_value(&WorkflowRunsSnapshot {
                workflows: summaries(registered),
                runs: list.runs,
                questions: list.questions,
                definition: Some(Some(definition_state(at))),
                unlisted: list.unlisted.map(Some),
            }),
        };
        self.sent = Some(now);
        message
    }
}

#[allow(clippy::cast_possible_wrap)]
fn definition_state(at: &State) -> WorkflowDefinitionState {
    WorkflowDefinitionState {
        revision: view::num(at.revision as i64),
        problem: at.problem.clone(),
    }
}

fn empty_list(at: Option<&State>) -> Value {
    to_value(&WorkflowRunsSnapshot {
        workflows: Vec::new(),
        runs: Vec::new(),
        questions: Vec::new(),
        definition: at.map(|at| Some(definition_state(at))),
        unlisted: None,
    })
}

fn failed(error: &Error) -> RpcError {
    RpcError::Die(error.to_string())
}

#[async_trait]
impl Streaming for Subscribe {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let changes_only = request.payload["changes"] == true;
        let service = &self.0;
        let mut switch = service.switched().await;
        loop {
            let current = switch.borrow_and_update().clone();
            let Switch::On(live) = current else {
                sink.send(vec![empty_list(None)]).await?;
                tokio::select! {
                    () = request.cancelled.cancelled() => return Ok(()),
                    changed = switch.changed() => if changed.is_err() { return Ok(()) },
                }
                continue;
            };
            // Subscribed before the first look, so no change is missed.
            let mut changes = service.changes.subscribe();
            let mut state = live.definitions.state();
            let at = state.borrow_and_update().clone();
            let registered = live.definitions.registered().borrow().clone();
            let list = async {
                if registered.disabled {
                    sink.send(vec![empty_list(Some(&at))]).await?;
                    std::future::pending::<()>().await;
                }
                let mut watcher = Watcher::default();
                let mut dirty = Dirty::default();
                loop {
                    let list = watcher
                        .look(service, &registered, &mut dirty)
                        .await
                        .map_err(|error| failed(&error))?;
                    let message = watcher.tell(list, &registered, &at, changes_only);
                    sink.send(vec![message]).await?;
                    changed(service, &mut changes, &mut dirty).await;
                }
                #[allow(unreachable_code)]
                Ok::<(), RpcError>(())
            };
            // Each loading of the definitions and each turn of the switch
            // starts over on a whole list.
            tokio::select! {
                () = request.cancelled.cancelled() => return Ok(()),
                ended = list => return ended,
                changed = state.changed() => if changed.is_err() {
                    // The switch is being turned off.
                    tokio::select! {
                        () = request.cancelled.cancelled() => return Ok(()),
                        changed = switch.changed() => if changed.is_err() { return Ok(()) },
                    }
                },
                changed = switch.changed() => if changed.is_err() { return Ok(()) },
            }
        }
    }
}

async fn counted(service: &Service) -> Result<Value, RpcError> {
    let (needs_you, active, total) = service
        .ports
        .store
        .get()
        .read(|conn| -> Result<_, Error> { Ok(store::counts(conn)?) })
        .await
        .map_err(|error| failed(&error))?;
    Ok(json!({ "needsYou": needs_you, "active": active, "total": total }))
}

#[async_trait]
impl Streaming for Counts {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let none = json!({ "needsYou": 0, "active": 0, "total": 0 });
        let service = &self.0;
        let mut switch = service.switched().await;
        loop {
            let current = switch.borrow_and_update().clone();
            let Switch::On(live) = current else {
                sink.send(vec![none.clone()]).await?;
                tokio::select! {
                    () = request.cancelled.cancelled() => return Ok(()),
                    changed = switch.changed() => if changed.is_err() { return Ok(()) },
                }
                continue;
            };
            let mut changes = service.changes.subscribe();
            let mut state = live.definitions.state();
            state.borrow_and_update();
            let disabled = live.definitions.registered().borrow().disabled;
            let counts = async {
                if disabled {
                    sink.send(vec![none.clone()]).await?;
                    std::future::pending::<()>().await;
                }
                let mut sent = None;
                let mut dirty = Dirty::default();
                loop {
                    let counts = counted(service).await?;
                    if sent.as_ref() != Some(&counts) {
                        sink.send(vec![counts.clone()]).await?;
                        sent = Some(counts);
                    }
                    changed(service, &mut changes, &mut dirty).await;
                    dirty.runs.clear();
                }
                #[allow(unreachable_code)]
                Ok::<(), RpcError>(())
            };
            tokio::select! {
                () = request.cancelled.cancelled() => return Ok(()),
                ended = counts => return ended,
                changed = state.changed() => if changed.is_err() {
                    tokio::select! {
                        () = request.cancelled.cancelled() => return Ok(()),
                        changed = switch.changed() => if changed.is_err() { return Ok(()) },
                    }
                },
                changed = switch.changed() => if changed.is_err() { return Ok(()) },
            }
        }
    }
}
