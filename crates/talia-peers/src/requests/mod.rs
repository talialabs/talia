//! Links an agent asks the user to make (`PeerLinkRequests.ts`). The user
//! answers in a card of the agent's thread, and the pairing code goes from
//! there straight to the link: never into the thread, and never to the agent.
//! Asking does not wait. The answer reaches the agent as a message.

pub(crate) mod card;

use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Map, Value, json};
use talia_app::{Need, RpcError, Want};
use talia_contracts::{
    OrchestrationV2LinkRequestStatus as LinkStatus, OrchestrationV2TurnItemLinkRequest as LinkCard,
};
use talia_contracts_rpc::{
    PeerLink, PeerLinkCreateInput, PeerLinkRequestAnswerInput,
    PeerLinkRequestAnswerInputAnswer as Given, PeerLinkRequestFailureReason as Reason,
};
use talia_kernel::{
    AgentCaller, AgentToolFailure, Dispatcher, Env, KeyedLocks, Reads, RecordFilter,
};
use talia_model::{
    Command, CommandId, InternalCommand, NodeId, RecordField, RunId, ThreadId, TurnItem, TurnItemId,
};
use talia_prims::js::encode_uri_component;
use talia_rules::is_active_run;

use crate::calls::client::failure;
use crate::links::PeerLinks;
use crate::transport::encoded;

const TAG: &str = "PeerLinkRequestError";

/// The request as it was asked. Every update of its card repeats it.
struct Asked {
    id: TurnItemId,
    thread_id: ThreadId,
    run_id: RunId,
    node_id: NodeId,
    /// `url`, `reason`, `environmentId`, `hint` and `requestedAccess`.
    fields: Map<String, Value>,
}

const ASKED: [&str; 5] = ["url", "reason", "environmentId", "hint", "requestedAccess"];

fn card_id(caller: &AgentCaller, key: &str) -> String {
    let parts = [caller.thread_id.as_ref(), &caller.request_namespace, key];
    let parts = parts.map(|part| encode_uri_component(part).unwrap_or_default());
    format!("turn-item:link-request:{}", parts.join(":"))
}

fn linked(link: &PeerLink) -> Value {
    json!({
        "linkStatus": "linked",
        "linkedEnvironmentId": link.environment_id,
        "linkedLabel": link.label,
        "linkedAccess": link.access,
    })
}

/// What the agent calls the machine: its address, its id, or nothing yet.
fn target(card: &Value) -> &str {
    let text = |key: &str| card[key].as_str();
    text("url")
        .or_else(|| text("environmentId"))
        .unwrap_or("a machine")
}

/// What a retry hears: how the card stands, without anything the user typed.
fn result_of(card: &LinkCard) -> Value {
    let stored = serde_json::to_value(card).unwrap_or_default();
    match card.link_status {
        LinkStatus::Pending => json!({ "status": "pending", "turnItemId": card.id }),
        LinkStatus::Linked => json!({
            "status": "linked",
            "environmentId": stored["linkedEnvironmentId"],
            "label": stored["linkedLabel"].as_str().unwrap_or(target(&stored)),
            "access": stored["linkedAccess"],
        }),
        LinkStatus::Failed => json!({
            "status": "failed",
            "message": stored["failure"].as_str().unwrap_or("The link could not be made."),
        }),
        LinkStatus::Declined | LinkStatus::Cancelled => json!({ "status": card.link_status }),
    }
}

/// What the agent is told of an answer, and what to do next. It never holds
/// the pairing code.
fn notice(asked: &Value, outcome: &Value) -> (String, Value) {
    let target = target(asked);
    let text = |key: &str| outcome[key].as_str();
    let (text, status, summary) = match text("linkStatus") {
        Some("linked") => {
            let label = text("linkedLabel").unwrap_or(target);
            let access = text("linkedAccess").unwrap_or_default();
            let id = text("linkedEnvironmentId").unwrap_or_default();
            (
                format!(
                    "The user linked {label} with {access} access. Pass environmentId {id} to act there: to run a task there and report back in this conversation, use delegate_task with target.environmentId {id}. Use t3_thread_handoff only when the user asks to move this conversation there."
                ),
                "completed",
                format!("Linked {label}"),
            )
        }
        Some("failed") => {
            let why = text("failure").unwrap_or("the other environment refused");
            (
                format!(
                    "Linking {target} failed: {why}. Call t3_environment_link again if the user still wants it."
                ),
                "failed",
                format!("Could not link {target}"),
            )
        }
        _ => (
            format!("The user declined to link {target}."),
            "cancelled",
            format!("Declined to link {target}"),
        ),
    };
    let notification = json!({
        "source": { "kind": "background_task" },
        "outcome": status,
        "summary": summary,
    });
    (text, notification)
}

fn refused(reason: Reason) -> RpcError {
    RpcError::Fail(json!({ "_tag": TAG, "reason": reason }))
}

/// A card that is being answered, or waits for its turn to be.
struct Answering<'a> {
    all: &'a Mutex<Vec<TurnItemId>>,
    id: TurnItemId,
}

impl Drop for Answering<'_> {
    fn drop(&mut self) {
        let mut all = self.all.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(at) = all.iter().position(|id| *id == self.id) {
            all.swap_remove(at);
        }
    }
}

/// See the module.
pub(crate) struct Requests {
    pub links: PeerLinks,
    pub env: Need<Env>,
    pub reads: Want<dyn Reads>,
    pub dispatcher: Want<dyn Dispatcher>,
    /// One answer to a card at a time: two that race must not both link.
    cards: KeyedLocks<TurnItemId>,
    answering: Mutex<Vec<TurnItemId>>,
    /// Held to read a card before its answer and to record the answer, never
    /// while linking. A link ends older cards that ask for the same, but not
    /// one that is being answered.
    threads: KeyedLocks<ThreadId>,
}

impl Requests {
    pub(crate) fn new(
        links: PeerLinks,
        env: Need<Env>,
        reads: Want<dyn Reads>,
        dispatcher: Want<dyn Dispatcher>,
    ) -> Self {
        Self {
            links,
            env,
            reads,
            dispatcher,
            cards: KeyedLocks::default(),
            answering: Mutex::default(),
            threads: KeyedLocks::default(),
        }
    }

    fn begin(&self, id: &TurnItemId) -> Answering<'_> {
        let mut all = self.answering.lock();
        let all = all.as_mut().map_err(|broken| broken.get_mut());
        all.unwrap_or_else(|all| all).push(id.clone());
        Answering {
            all: &self.answering,
            id: id.clone(),
        }
    }

    fn reads(&self) -> Result<&Arc<dyn Reads>, String> {
        self.reads.get().ok_or_else(|| "no threads".to_owned())
    }

    async fn card(&self, thread: &ThreadId, id: &TurnItemId) -> Result<Option<LinkCard>, String> {
        let filter = RecordFilter {
            turn_item_types: Some(vec!["link_request"]),
            message_roles: Some(Vec::new()),
            ..RecordFilter::default()
        };
        let read = self.reads()?;
        let read = read.thread_records(thread, &[RecordField::TurnItems], filter);
        let records = read.await.map_err(|error| error.to_string())?;
        if records.thread.deleted_at.is_some() {
            return Ok(None);
        }
        let found = records.turn_items.into_iter().find_map(|item| match item {
            TurnItem::LinkRequest(card) if &card.id == id => Some(*card),
            _ => None,
        });
        Ok(found)
    }

    /// The link to an environment, unless it expired: that one needs a new
    /// pairing code, which only a card asks for.
    async fn usable(&self, environment: &str) -> Result<Option<PeerLink>, crate::links::Failure> {
        let link = self.links.get(environment).await?;
        Ok(link.filter(|link| link.expires_at > self.links.now()))
    }

    async fn record(
        &self,
        asked: &Asked,
        outcome: &Value,
        command_id: String,
        wake: Option<Value>,
        answering: bool,
    ) -> Result<(), String> {
        let mut command = json!({
            "type": card::COMMAND,
            "commandId": CommandId::new(command_id).map_err(|error| error.to_string())?,
            "threadId": asked.thread_id,
            "runId": asked.run_id,
            "nodeId": asked.node_id,
            "turnItemId": asked.id,
        });
        if let Some(command) = command.as_object_mut() {
            command.extend(asked.fields.clone());
            command.extend(outcome.as_object().cloned().unwrap_or_default());
            if let Some(wake) = wake {
                command.insert("wake".to_owned(), wake);
            }
            if answering {
                let ids = self.answering.lock();
                let ids = ids.unwrap_or_else(PoisonError::into_inner).clone();
                command.insert("answeringTurnItemIds".to_owned(), json!(ids));
            }
        }
        let command: InternalCommand =
            serde_json::from_value(command).map_err(|error| error.to_string())?;
        let dispatcher = self.dispatcher.get().cloned();
        let dispatcher = dispatcher.ok_or("No orchestrator is running.")?;
        // Runs to its end when whoever asked leaves.
        let sent = tokio::spawn(async move {
            let sent = dispatcher.dispatch(Command::from(command), Default::default());
            sent.await.map(drop).map_err(|error| error.to_string())
        });
        sent.await.map_err(|error| error.to_string())?
    }

    fn asked(card: &LinkCard) -> Option<Asked> {
        let stored = serde_json::to_value(card).ok()?;
        let fields = ASKED.into_iter().filter_map(|key| {
            let value = stored.get(key).filter(|value| !value.is_null())?;
            Some((key.to_owned(), value.clone()))
        });
        Some(Asked {
            id: card.id.clone(),
            thread_id: card.thread_id.clone(),
            run_id: card.run_id.clone()?,
            node_id: card.node_id.clone()?,
            fields: fields.collect(),
        })
    }

    /// Ends a card that still waits when its agent asks again for a machine
    /// that was linked meanwhile. The call itself answers with the link.
    async fn close_as_linked(
        &self,
        thread: &ThreadId,
        id: &TurnItemId,
        link: &PeerLink,
    ) -> Result<(), String> {
        let _begun = self.begin(id);
        let _card = self.cards.lock(id.clone()).await;
        let _thread = self.threads.lock(thread.clone()).await;
        let card = self.card(thread, id).await?;
        let card = card.filter(|card| card.link_status == LinkStatus::Pending);
        let Some(asked) = card.as_ref().and_then(Self::asked) else {
            return Ok(());
        };
        let command_id = format!("link-request:{id}:linked-on-retry");
        self.record(&asked, &linked(link), command_id, None, true)
            .await
    }

    /// `t3_environment_link`: shows the card and returns at once.
    pub(crate) async fn ask(
        &self,
        caller: &AgentCaller,
        arguments: &Map<String, Value>,
    ) -> Result<Value, AgentToolFailure> {
        let error = |message: String| failure("orchestration_error", message);
        let unreadable = |why: String| error(format!("Unable to read the link request: {why}"));
        let text = |key: &str| arguments.get(key).and_then(Value::as_str);
        if text("url").is_some() && text("environmentId").is_some() {
            return Err(failure(
                "invalid_request",
                "Pass either environmentId or url, not both. Pass neither to let the user pick the machine.",
            ));
        }
        let own_key = text("clientRequestId");
        let id_of =
            |key: &str| TurnItemId::new(card_id(caller, key)).map_err(|why| error(why.to_string()));
        // A machine that is linked already needs no card.
        if let Some(environment) = text("environmentId") {
            let link = self.usable(environment).await;
            if let Some(link) = link.map_err(|failed| error(failed.message))? {
                if let Some(key) = own_key {
                    let id = id_of(key)?;
                    self.close_as_linked(&caller.thread_id, &id, &link)
                        .await
                        .map_err(|why| error(format!("Could not close the link request: {why}")))?;
                }
                return Ok(json!({
                    "status": "linked",
                    "environmentId": link.environment_id,
                    "label": link.label,
                    "access": link.access,
                }));
            }
        }
        let key = match own_key {
            Some(key) => key.to_owned(),
            None => self.env.get().uuids.v4(),
        };
        let id = id_of(&key)?;
        if own_key.is_some() {
            let card = self.card(&caller.thread_id, &id).await;
            if let Some(card) = card.map_err(unreadable)? {
                return Ok(result_of(&card));
            }
        }
        let filter = RecordFilter {
            message_roles: Some(Vec::new()),
            ..RecordFilter::default()
        };
        let reads = self.reads().map_err(unreadable)?;
        let records = reads.thread_records(&caller.thread_id, &[RecordField::Runs], filter);
        let records = records.await.map_err(|why| unreadable(why.to_string()))?;
        let run = records.runs.iter().filter(|run| is_active_run(run));
        let run = run
            .max_by_key(|run| run.ordinal)
            .filter(|run| run.provider_instance_id == caller.instance_id);
        let Some((run, node)) = run.and_then(|run| Some((run, run.root_node_id.clone()?))) else {
            return Err(failure(
                "parent_not_active",
                "Asking to link an environment requires an active run owned by this MCP provider session.",
            ));
        };
        // Anything can answer at an address, so a card for one names no machine.
        let mut fields: Map<String, Value> = { ASKED.into_iter() }
            .filter_map(|key| Some((key.to_owned(), arguments.get(key)?.clone())))
            .collect();
        fields
            .entry("reason")
            .or_insert_with(|| Value::String(String::new()));
        let asked = Asked {
            id: id.clone(),
            thread_id: caller.thread_id.clone(),
            run_id: run.id.clone(),
            node_id: node,
            fields,
        };
        let part = |text: &str| encode_uri_component(text).unwrap_or_default();
        let command_id = format!(
            "command:mcp:{}:link-pending:{}",
            part(&caller.request_namespace),
            part(&key)
        );
        let pending = json!({ "linkStatus": "pending" });
        self.record(&asked, &pending, command_id, None, false)
            .await
            .map_err(|why| error(format!("Could not record the link request: {why}")))?;
        Ok(json!({ "status": "pending", "turnItemId": id }))
    }

    /// Links the machine the user picked, or finds the link they keep.
    async fn outcome(&self, answer: Given) -> Value {
        let failed = |message: String| json!({ "linkStatus": "failed", "failure": message });
        match answer {
            Given::Decline(_) => json!({ "linkStatus": "declined" }),
            Given::UseExisting(existing) => {
                match self.usable(existing.environment_id.as_str()).await {
                    Ok(Some(link)) => linked(&link),
                    Ok(None) => failed(
                        "That environment is no longer linked here, or its link expired. Link it again."
                            .to_owned(),
                    ),
                    Err(error) => failed(error.message),
                }
            }
            Given::Link(link) => {
                let mut urls = link.urls.into_iter();
                let Some(url) = urls.next() else {
                    return failed("No address was given.".to_owned());
                };
                let others: Vec<_> = urls.collect();
                let input = PeerLinkCreateInput {
                    url,
                    alternate_urls: (!others.is_empty()).then_some(others),
                    pairing_code: link.pairing_code,
                    access: link.access,
                    expected_environment_id: link.environment_id,
                    expected_label: link.label,
                };
                match self.links.link(&input, false).await {
                    Ok((link, _)) => linked(&link),
                    Err(error) => failed(error.message),
                }
            }
        }
    }

    /// `peerLinks.answerRequest`: answers a card that waits, and tells the
    /// agent.
    pub(crate) async fn answer(
        &self,
        input: PeerLinkRequestAnswerInput,
    ) -> Result<Value, RpcError> {
        let PeerLinkRequestAnswerInput {
            thread_id,
            turn_item_id: id,
            answer,
        } = input;
        let _begun = self.begin(&id);
        let _card = self.cards.lock(id.clone()).await;
        let asked = {
            let _thread = self.threads.lock(thread_id.clone()).await;
            let card = self.card(&thread_id, &id).await.map_err(|error| {
                tracing::warn!(%error, "Could not load a link request");
                refused(Reason::LoadFailed)
            })?;
            let card = card.ok_or_else(|| refused(Reason::NotFound))?;
            let asked = Self::asked(&card).ok_or_else(|| refused(Reason::NotFound))?;
            if card.link_status != LinkStatus::Pending {
                return Err(refused(Reason::AlreadyAnswered));
            }
            asked
        };
        let names = |key: &str| asked.fields.contains_key(key);
        let picked = matches!(&answer, Given::Link(link) if link.environment_id.is_some());
        // An older server put what answered at the address beside it. Linking
        // that could send the pairing code of a machine to the address.
        let outcome = if names("url") && names("environmentId") && picked {
            json!({
                "linkStatus": "failed",
                "failure": "This request is from before an update. Ask for the link again.",
            })
        } else {
            self.outcome(answer).await
        };
        let (text, notification) = notice(&Value::Object(asked.fields.clone()), &outcome);
        let wake = json!({
            "messageId": format!("message:link-request:{id}"),
            "text": text,
            "notification": notification,
        });
        // If Stop closed the card meanwhile it stays closed. The link stands,
        // and the settings list it.
        let _thread = self.threads.lock(thread_id).await;
        let status = outcome["linkStatus"].as_str().unwrap_or_default();
        let command_id = format!("link-request:{id}:{status}");
        let recorded = self.record(&asked, &outcome, command_id, Some(wake), true);
        recorded.await.map_err(|error| {
            tracing::warn!(%error, "Could not record the answer to a link request");
            refused(Reason::RecordFailed)
        })?;
        Ok(encoded(&()))
    }
}
