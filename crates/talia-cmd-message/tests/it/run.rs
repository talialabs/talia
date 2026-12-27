//! Runs the handler on an answer's starting point, with its clock and its ids.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::Want;
use talia_cmd_control::{Control, Services as ControlServices};
use talia_cmd_fork::Handoffs;
use talia_cmd_message::{MessageDispatch, QueuedMessages, Services};
use talia_contracts::stored;
use talia_fold::MemoryOverlay;
use talia_kernel::testing::id;
use talia_kernel::{
    Cause, CommandHandler, CommandTable, Decide, DispatchError, Env, KeyedLocks, Overlay, Plan,
    PolicyResolver, Reads, Sessions,
};
use talia_model::*;
use talia_prims::{ManualClock, UuidSource};
use talia_provider::{
    AdapterCatalog, AdapterError, OpenAdapterSession, OpenSession, ProviderAdapter, RuntimePolicy,
    SelectionTransition,
};

use crate::sessions::Alive;
use crate::stored::{Stored, parse};

pub fn answer(name: &str) -> Value {
    let path = format!(
        "{}/tests/upstream/expected/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
    let mut answer: Value = serde_json::from_str(&text).unwrap();
    // A refusal is put into talia's words where it goes out.
    let refused = answer["result"].get("error").cloned();
    talia_agent_names::told(&mut answer);
    if let Some(refused) = refused {
        answer["result"]["error"] = refused;
    }
    answer
}

/// Hands out the ids upstream drew, in its order.
struct Drawn {
    v7: Mutex<VecDeque<String>>,
    v4: Mutex<VecDeque<String>>,
}

impl Drawn {
    fn by(answer: &Value) -> Self {
        let events = answer["plan"]["events"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let known = answer["before"].to_string();
        let mut sessions = VecDeque::new();
        for event in &events {
            let session = event["payload"]["providerSessionId"].as_str();
            let new = session
                .filter(|id| event["type"] == "provider-thread.updated" && !known.contains(id));
            // An agent with one process for all threads needs no new id.
            let uuid = new.and_then(|id| id.rsplit(':').next());
            if let Some(uuid) = uuid.filter(|end| *end != "shared") {
                sessions.push_back(uuid.to_owned());
            }
        }
        let ids = events.iter().map(|event| {
            let id = event["id"].as_str().unwrap();
            id.strip_prefix("event:").unwrap().to_owned()
        });
        // A session is drawn first, then what a fork is told, then a transfer
        // and its handoff, then the handoff of an imported conversation, which
        // has no transfer, and last that of a merge.
        let drawn = |kind: &str, wanted: &dyn Fn(&Value) -> bool| -> Vec<String> {
            let events = events.iter().filter(|event| event["type"] == kind);
            let payloads = events.map(|event| &event["payload"]);
            let ids = payloads.filter(|payload| wanted(payload)).map(|payload| {
                let id = payload["id"].as_str().unwrap();
                id.rsplit(':').next().unwrap().to_owned()
            });
            ids.collect()
        };
        let of_transfer = |kind: &'static str| {
            move |handoff: &Value| {
                let transfer = handoff["transferId"].as_str();
                transfer.map_or(kind.is_empty(), |id| {
                    !kind.is_empty() && id.starts_with(&format!("context-transfer:type:{kind}:"))
                })
            }
        };
        let handoff = "context-handoff.updated";
        sessions.extend(drawn(handoff, &of_transfer("fork")));
        sessions.extend(drawn("context-transfer.created", &|_| true));
        sessions.extend(drawn(handoff, &of_transfer("provider_handoff")));
        sessions.extend(drawn(handoff, &of_transfer("")));
        sessions.extend(drawn(handoff, &of_transfer("merge_back")));
        Self {
            v7: Mutex::new(ids.collect()),
            v4: Mutex::new(sessions),
        }
    }
}

impl UuidSource for Drawn {
    fn v4(&self) -> String {
        let next = self.v4.lock().unwrap().pop_front();
        next.unwrap_or_else(|| "one more than upstream drew".to_owned())
    }
    fn v7(&self) -> String {
        let next = self.v7.lock().unwrap().pop_front();
        next.unwrap_or_else(|| "one more than upstream drew".to_owned())
    }
}

struct Agent {
    instance: ProviderInstanceId,
    driver: ProviderDriverKind,
    capabilities: ProviderCapabilities,
    transition: SelectionTransition,
    needs_own_turn: bool,
    continuation_key: Option<String>,
}

fn transition(agent: &Value) -> SelectionTransition {
    let wanted = &agent["selectionTransition"];
    match wanted["type"].as_str() {
        None | Some("apply_on_next_turn") => SelectionTransition::ApplyOnNextTurn,
        Some("restart_session") => SelectionTransition::RestartSession,
        Some("reject") => SelectionTransition::Reject {
            reason: wanted["reason"].as_str().unwrap().to_owned(),
        },
        Some(other) => panic!("{other}"),
    }
}

#[async_trait]
impl ProviderAdapter for Agent {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.instance
    }
    fn driver(&self) -> &ProviderDriverKind {
        &self.driver
    }
    fn continuation_key(&self) -> String {
        let own = format!("{}:instance:{}", self.driver, self.instance);
        self.continuation_key.clone().unwrap_or(own)
    }
    async fn capabilities(&self) -> Result<ProviderCapabilities, AdapterError> {
        Ok(self.capabilities.clone())
    }
    async fn plan_selection_transition(
        &self,
        _current: &ModelSelection,
        _target: &ModelSelection,
        _session: &ProviderCapabilities,
    ) -> Result<SelectionTransition, AdapterError> {
        Ok(self.transition.clone())
    }
    async fn needs_own_turn(&self, _text: &str, _thread: &ProviderThreadId) -> bool {
        self.needs_own_turn
    }
    async fn open_session(&self, _input: OpenSession) -> Result<OpenAdapterSession, AdapterError> {
        panic!("a decision opens no session")
    }
}

struct Agents(Vec<Arc<Agent>>);

#[async_trait]
impl AdapterCatalog for Agents {
    async fn get(&self, instance: &ProviderInstanceId) -> Option<Arc<dyn ProviderAdapter>> {
        let found = self.0.iter().find(|agent| agent.instance == *instance);
        found.map(|agent| agent.clone() as Arc<dyn ProviderAdapter>)
    }
    async fn list(&self) -> Vec<ProviderInstanceId> {
        self.0.iter().map(|agent| agent.instance.clone()).collect()
    }
}

struct Folder;

#[async_trait]
impl PolicyResolver for Folder {
    async fn resolve(
        &self,
        thread: &Thread,
        _selection: &ModelSelection,
        _include_workspace: bool,
    ) -> Result<RuntimePolicy, Cause> {
        let worktree = thread.worktree_path.as_ref();
        Ok(RuntimePolicy {
            runtime_mode: thread.runtime_mode,
            interaction_mode: thread.interaction_mode,
            cwd: Some(
                worktree
                    .map_or("/workspace", |path| path.as_str())
                    .to_owned(),
            ),
            approval_policy: None,
            sandbox_policy: None,
            max_runtime_mode: None,
            workspace: None,
            environment: Default::default(),
        })
    }
}

/// The services of an answer: its agents, and `/workspace` for every thread.
pub fn services(answer: &Value) -> Services {
    let agents = answer["providers"].as_object().unwrap().iter();
    let agents = agents.map(|(instance, agent)| {
        Arc::new(Agent {
            instance: id(instance),
            driver: id(agent["driver"].as_str().unwrap()),
            capabilities: parse(&agent["capabilities"]),
            transition: transition(agent),
            needs_own_turn: agent["needsOwnTurn"] == true,
            continuation_key: agent["continuationKey"].as_str().map(str::to_owned),
        })
    });
    let adapters: Arc<dyn AdapterCatalog> = Arc::new(Agents(agents.collect()));
    Services {
        adapters: Want::ready(adapters.clone()),
        handoffs: Want::ready(Arc::new(Handoffs {
            adapters: Want::ready(adapters),
        })),
        policy: Want::ready(Arc::new(Folder)),
        sessions: Want::ready(Arc::new(Alive::before(answer))),
        queue: Want::absent(),
        holds: Want::absent(),
        settings: Want::absent(),
        delegation: Want::absent(),
    }
}

pub struct Decided {
    pub outcome: Result<Plan, DispatchError>,
    /// Reads that upstream did not make.
    pub own_reads: Vec<Value>,
}

/// `threadCreateInitialMessage`.
fn first_message(create: &Value) -> Value {
    let mut message = create["initialMessage"].clone();
    let strategy = { message.as_object_mut().unwrap() }.remove("workspaceStrategy");
    message["type"] = json!("message.dispatch");
    message["dispatchMode"] = match strategy {
        Some(strategy) => json!({ "type": "defer_start", "workspaceStrategy": strategy }),
        None => json!({ "type": "start_immediately" }),
    };
    for key in [
        "commandId",
        "threadId",
        "modelSelection",
        "createdBy",
        "creationSource",
    ] {
        message[key] = create[key].clone();
    }
    message
}

/// Decides `answer.command` where upstream decided it.
pub async fn decide(answer: &Value, services: Services) -> Decided {
    let creates = answer["command"]["type"] == "thread.create";
    let command = match creates {
        true => first_message(&answer["command"]),
        false => answer["command"].clone(),
    };
    let command = match command["type"].as_str() {
        Some("run.output.submit") => Command::from(parse::<InternalCommand>(&command)),
        _ => Command::from(parse::<ClientCommand>(&command)),
    };
    let now: Timestamp = serde_json::from_value(answer["now"].clone()).unwrap();
    let env = Env {
        clock: Arc::new(ManualClock::at(now.epoch_millis())),
        uuids: Arc::new(Drawn::by(answer)),
    };
    let stored = Arc::new(Stored::new(answer));
    let reads: Arc<dyn Reads> = stored.clone();
    let overlay: Arc<dyn Overlay> = Arc::new(MemoryOverlay);
    let sessions: Arc<dyn Sessions> = Arc::new(Alive::before(answer));
    let mut commands = CommandTable::default();
    let control = Arc::new(Control::new(ControlServices {
        sessions: Want::ready(sessions),
        delegation: Want::absent(),
        settings: Want::absent(),
    }));
    let queued = Arc::new(QueuedMessages::new(services.clone()));
    let message = Arc::new(MessageDispatch::new(services));
    commands.insert("run.interrupt", control.clone());
    commands.insert("runtime-request.respond", control.clone());
    commands.insert("message.dispatch", message.clone());
    commands.insert("run.output.submit", message.clone());
    let handler: Arc<dyn CommandHandler> = match answer["command"]["type"].as_str() {
        Some("runtime-request.respond") => control,
        Some(kind) if QueuedMessages::COMMANDS.contains(&kind) => queued,
        _ => message,
    };
    let locks = KeyedLocks::default();
    let lock = locks.thread(command.thread_id().clone()).await;
    let mut cx = Decide::new(&lock, &env, &reads, &overlay, &commands);
    if let Some(limit) = answer.get("limit").filter(|limit| !limit.is_null()) {
        cx.mode_limit = Some((
            parse(&limit["runtimeMode"]),
            parse(&limit["interactionMode"]),
        ));
    }
    cx.dispose_whole_cohort = answer["settles"] == true;
    if creates {
        // `thread.create` is another crate's; take what upstream planned for it.
        let created = answer["plan"]["events"][0].clone();
        cx.plan
            .events
            .push(serde_json::from_value(created).unwrap());
        env.uuids.v7();
    }
    let result = handler.decide(&mut cx, &command).await;
    let own_reads = stored.own.lock().unwrap().clone();
    Decided {
        outcome: result.map(|()| cx.plan),
        own_reads,
    }
}

pub fn plan_json(plan: &Plan) -> Value {
    let effects: Vec<Value> = { plan.effects.iter() }
        .map(|effect| {
            json!({
                "id": effect.id,
                "commandId": effect.command_id,
                "threadId": effect.thread_id,
                "request": effect.request,
            })
        })
        .collect();
    let mut out = json!({
        "events": stored::to_value(&plan.events).unwrap(),
        "effects": effects,
    });
    if let Some(cancel) = &plan.cancel_effects {
        assert!(cancel.thread_ids.is_empty());
        out["cancelUnsettledEffects"] = json!({
            "effectTypes": cancel.kinds,
            "reason": cancel.reason,
        });
    }
    out
}

/// An error as `upstream-decide` describes one.
pub fn error_json(error: &DispatchError) -> Value {
    let tag = match error {
        DispatchError::Dispatch { .. } => "OrchestratorDispatchError",
        DispatchError::Rejected { .. } => "OrchestratorCommandRejectedError",
        DispatchError::Projection { .. } => "OrchestratorProjectionError",
        DispatchError::Adapter { .. } => "OrchestratorProviderAdapterError",
        DispatchError::AboveModeLimit { .. } => "OrchestratorThreadAboveModeLimitError",
        DispatchError::SteerBlockedByQuestion { .. } => "OrchestratorSteerBlockedByQuestionError",
        other => panic!("{other:?}"),
    };
    let cause = cause_of(error);
    json!({ "tag": tag, "message": error.to_string(), "cause": cause })
}

fn cause_of(error: &DispatchError) -> Option<String> {
    match error {
        DispatchError::Dispatch { cause, .. }
        | DispatchError::Rejected { cause, .. }
        | DispatchError::Projection { cause, .. }
        | DispatchError::Adapter { cause, .. } => cause.as_ref().map(ToString::to_string),
        _ => None,
    }
}
