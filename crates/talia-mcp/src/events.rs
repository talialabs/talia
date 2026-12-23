//! The `events/*` methods of 2026-07-28 over the milestone hub:
//! `milestones/MilestoneEvents.ts` and what Effect's `internal/mcpEvents.ts`
//! does around it. Who sees which type is in
//! `docs/design/as-built/talia-milestones.md`.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use axum::body::Body;
use axum::http::StatusCode;
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::future::BoxFuture;
use futures_util::stream::{self, BoxStream, StreamExt as _};
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use talia_milestones::{Filter, From, Hub, Item, Milestone, Positioned};
use talia_prims::clock::{Clock, Sleep};
use tokio_util::sync::CancellationToken;

use crate::caller::Caller;
use crate::rpc::{self, RpcFailure};
use crate::webhooks::{Subscribe, Webhooks};

const NOT_FOUND: i32 = -32023;
const FORBIDDEN: i32 = -32024;

/// The types, in upstream's order.
const SENT: [&str; 12] = [
    "thread.run_settled",
    "thread.needs_input",
    "thread.input_resolved",
    "thread.guest_request",
    "thread.guest_request_resolved",
    "pr.watch_wake",
    "workflow.run_started",
    "workflow.needs_input",
    "workflow.input_resolved",
    "workflow.run_paused",
    "workflow.run_resumed",
    "workflow.run_ended",
];

const DEFAULT_MAX_EVENTS: u64 = 100;
const MAX_EVENTS: u64 = 1_000;
const NEXT_POLL_MS: u64 = 30_000;
const DEFAULT_HEARTBEAT_MS: u64 = 30_000;
const MIN_HEARTBEAT_MS: u64 = 1_000;
const MAX_HEARTBEAT_MS: u64 = 300_000;
/// `Number.MAX_SAFE_INTEGER`.
const MAX_INTEGER: f64 = 9_007_199_254_740_991.0;

struct Type {
    name: &'static str,
    /// As `events/list` describes it.
    json: String,
}

/// The descriptions are upstream's, from `data/events.json`, which
/// `tests/upstream/record.sh` writes.
static TYPES: LazyLock<Vec<Type>> = LazyLock::new(|| {
    let listed = talia_json::parse(include_str!("../data/events.json"));
    let listed = listed.ok().and_then(|listed| match listed {
        Value::Array(listed) => Some(listed),
        _ => None,
    });
    let mut types = Vec::new();
    for described in listed.unwrap_or_default() {
        let name = described["name"].as_str().unwrap_or_default();
        let Some(name) = SENT.into_iter().find(|sent| *sent == name) else {
            continue;
        };
        types.push(Type {
            name,
            json: talia_json::stringify(&described),
        });
    }
    types
});

fn of_workflows(name: &str) -> bool {
    name.starts_with("workflow.")
}

/// The types this caller may know of: only a client outside a thread, and the
/// runs of workflows only with Labs → Workflows.
fn visible(caller: &Caller) -> impl Iterator<Item = &'static Type> {
    let outside = caller.outside().is_some();
    let workflows = caller.workflows;
    TYPES
        .iter()
        .filter(move |kind| outside && (workflows || !of_workflows(kind.name)))
}

/// The `events` of `events/list`, comma separated.
pub(crate) fn listed(hub: Option<&Hub>, caller: &Caller) -> String {
    let types = hub.into_iter().flat_map(|_| visible(caller));
    let types: Vec<&str> = types.map(|kind| kind.json.as_str()).collect();
    types.join(",")
}

/// The hub and the type a request names, if the caller may know of it.
fn named<'a>(
    hub: Option<&'a Arc<Hub>>,
    caller: &Caller,
    name: &str,
) -> Result<(&'a Arc<Hub>, &'static str), RpcFailure> {
    let kind = visible(caller).find(|kind| kind.name == name);
    hub.zip(kind)
        .map(|(hub, kind)| (hub, kind.name))
        .ok_or_else(|| {
            RpcFailure::new(NOT_FOUND, format!("Event '{name}' not found"))
                .with_data(json!({ "kind": "event" }))
        })
}

/// A whole number of at least `least`, or nothing.
fn count(params: &Value, key: &str, least: u64) -> Result<Option<u64>, RpcFailure> {
    let Some(value) = params.get(key) else {
        return Ok(None);
    };
    let value = value
        .as_f64()
        .filter(|value| value.fract() == 0.0 && *value <= MAX_INTEGER);
    match value {
        Some(value) if value >= least as f64 => Ok(Some(value as u64)),
        _ => Err(RpcFailure::invalid_params()),
    }
}

/// The parameters every way of following shares.
struct Wanted<'a> {
    name: &'a str,
    arguments: Option<&'a Map<String, Value>>,
    cursor: Option<String>,
    max_age_ms: Option<u64>,
}

impl<'a> Wanted<'a> {
    fn read(params: &'a Value) -> Result<Self, RpcFailure> {
        let invalid = RpcFailure::invalid_params;
        let name = params["name"].as_str().ok_or_else(invalid)?;
        let arguments = match params.get("arguments") {
            None => None,
            Some(Value::Object(arguments)) => Some(arguments),
            Some(_) => return Err(invalid()),
        };
        let cursor = match &params["cursor"] {
            Value::Null => None,
            Value::String(cursor) => Some(cursor.clone()),
            _ => return Err(invalid()),
        };
        Ok(Self {
            name,
            arguments,
            cursor,
            max_age_ms: count(params, "maxAgeMs", 0)?,
        })
    }

    /// From where, and what of the named type: the client's own arguments.
    fn from(self, kind: &str) -> Result<From, RpcFailure> {
        let arguments = self.arguments;
        let given = |key: &str| {
            arguments
                .and_then(|arguments| arguments.get(key))
                .filter(|value| !value.is_null())
        };
        let refuse = |expected: &str, at: String| {
            let message = format!("Expected {expected}\n  at {at}");
            RpcFailure::new(rpc::INVALID_PARAMS, message)
        };
        let list = |key: &str| -> Result<Option<Vec<String>>, RpcFailure> {
            let Some(value) = given(key) else {
                return Ok(None);
            };
            let Some(items) = value.as_array() else {
                return Err(refuse("array | null", format!("[\"{key}\"]")));
            };
            let item = |(index, item): (usize, &Value)| {
                let at = || format!("[\"{key}\"][{index}]");
                let item = item.as_str().ok_or_else(|| refuse("string", at()))?;
                match talia_prims::js::trim(item) {
                    "" => Err(refuse("a non-blank string", at())),
                    item => Ok(item.to_owned()),
                }
            };
            items
                .iter()
                .enumerate()
                .map(item)
                .collect::<Result<_, _>>()
                .map(Some)
        };
        let mut filter = Filter {
            types: Some(vec![kind.to_owned()]),
            ..Filter::default()
        };
        // In the order of the schema, whose first fault is the one told.
        if of_workflows(kind) {
            filter.workflows = list("workflows")?;
        } else {
            filter.project_ids = list("projectIds")?;
            filter.thread_ids = list("threadIds")?;
        }
        filter.workflow_run_ids = list("workflowRunIds")?;
        filter.include_subagent_children = match given("includeSubagentChildren") {
            None => false,
            Some(Value::Bool(include)) => *include,
            Some(_) => {
                let at = "[\"includeSubagentChildren\"]".to_owned();
                return Err(refuse("boolean | null", at));
            }
        };
        Ok(From {
            cursor: self.cursor,
            max_age_ms: self.max_age_ms,
            filter,
        })
    }
}

/// An id a webhook header can carry, the same however the event is delivered.
fn event_id(milestone: &Milestone) -> String {
    let hash = URL_SAFE_NO_PAD.encode(Sha256::digest(milestone.id.as_bytes()));
    format!("evt_{}", &hash[..22])
}

pub(crate) fn occurrence(name: &str, positioned: &Positioned) -> Map<String, Value> {
    let event = positioned.event.as_ref();
    let mut occurrence = Map::new();
    occurrence.insert("eventId".to_owned(), event_id(event).into());
    occurrence.insert("name".to_owned(), name.into());
    occurrence.insert("timestamp".to_owned(), event.occurred_at.as_str().into());
    let data = serde_json::to_value(event).unwrap_or_default();
    occurrence.insert("data".to_owned(), data);
    occurrence
}

/// The members of an `events/poll` result after the ones every result has.
pub(crate) fn poll(
    hub: Option<&Arc<Hub>>,
    caller: &Caller,
    params: &Value,
) -> Result<String, RpcFailure> {
    let wanted = Wanted::read(params)?;
    let max = count(params, "maxEvents", 1)?.unwrap_or(DEFAULT_MAX_EVENTS);
    let (hub, kind) = named(hub, caller, wanted.name)?;
    let page = hub.read(&wanted.from(kind)?, max.min(MAX_EVENTS) as usize);
    let events = page
        .events
        .iter()
        .map(|event| occurrence(kind, event).into());
    let events = talia_json::stringify(&Value::Array(events.collect()));
    let cursor = talia_json::stringify(&page.cursor.into());
    Ok(format!(
        r#""events":{events},"cursor":{cursor},"truncated":{},"hasMore":{},"nextPollMs":{NEXT_POLL_MS}"#,
        page.truncated, page.has_more,
    ))
}

/// The `delivery` of a webhook request, and the rest its schema reads.
fn delivery(params: &Value) -> Result<&Map<String, Value>, RpcFailure> {
    params["delivery"]
        .as_object()
        .ok_or_else(RpcFailure::invalid_params)
}

/// The sign-in a webhook subscription belongs to.
fn principal(caller: &Caller) -> Result<&str, RpcFailure> {
    let outside = caller.outside().map(|client| client.session_id.as_str());
    outside.ok_or_else(|| {
        let why = "Webhook delivery needs an outside client's sign-in";
        RpcFailure::new(FORBIDDEN, why)
    })
}

/// The members of an `events/subscribe` result after the ones every result
/// has.
pub(crate) async fn subscribe(
    hub: Option<&Arc<Hub>>,
    webhooks: &Arc<Webhooks>,
    caller: &Caller,
    params: &Value,
    clock: &Arc<dyn Clock>,
    revoked: BoxFuture<'static, ()>,
) -> Result<String, RpcFailure> {
    let ttl = match params.get("ttlMs") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(_) => Some(count(params, "ttlMs", 0)?),
    };
    let delivery = delivery(params)?;
    let wanted = Wanted::read(params)?;
    let (hub, kind) = named(hub, caller, wanted.name)?;
    let ask = Subscribe {
        principal: principal(caller)?,
        name: kind,
        arguments: wanted.arguments.cloned().unwrap_or_default().into(),
        delivery,
        ttl,
        cursor: wanted.cursor.clone(),
        revoked,
    };
    let granted = webhooks
        .subscribe(ask, || wanted.from(kind), hub, clock)
        .await?;
    let json = |value: String| talia_json::stringify(&value.into());
    let mut result = format!(
        r#""id":{},"refreshBefore":{},"cursor":{},"truncated":{}"#,
        json(granted.id),
        json(granted.refresh_before),
        json(granted.cursor),
        granted.truncated,
    );
    if let Some(status) = granted.status {
        result.push_str(r#","deliveryStatus":"#);
        result.push_str(&talia_json::stringify(&status));
    }
    Ok(result)
}

/// `events/unsubscribe`: its result has nothing of its own.
pub(crate) fn unsubscribe(
    hub: Option<&Arc<Hub>>,
    webhooks: &Webhooks,
    caller: &Caller,
    params: &Value,
) -> Result<(), RpcFailure> {
    let delivery = delivery(params)?;
    let name = params["name"]
        .as_str()
        .ok_or_else(RpcFailure::invalid_params)?;
    let arguments = match params.get("arguments") {
        None => json!({}),
        Some(arguments @ Value::Object(_)) => arguments.clone(),
        Some(_) => return Err(RpcFailure::invalid_params()),
    };
    let (_, kind) = named(hub, caller, name)?;
    webhooks.unsubscribe(principal(caller)?, kind, &arguments, delivery)
}

/// What a stream needs besides the request.
pub(crate) struct Surroundings {
    pub clock: Arc<dyn Clock>,
    /// The server stops.
    pub stop: CancellationToken,
    /// The client's session is revoked or has expired.
    pub revoked: BoxFuture<'static, ()>,
    pub server_info: Value,
    pub keepalive: Duration,
}

struct Push {
    around: Surroundings,
    id: Value,
    kind: &'static str,
    items: BoxStream<'static, Item>,
    /// How far the client has been told or passed over.
    cursor: String,
    heartbeat_ms: u64,
    /// Due when nothing was sent for `heartbeat_ms`.
    heartbeat: Sleep,
    keepalive: Sleep,
}

enum Next {
    Revoked,
    Item(Option<Item>),
    Heartbeat,
    Keepalive,
}

impl Push {
    fn about(&self) -> Value {
        json!({ "io.modelcontextprotocol/subscriptionId": self.id })
    }

    fn notification(method: &str, params: Value) -> String {
        let method = format!("notifications/events/{method}");
        let message = json!({ "jsonrpc": "2.0", "method": method, "params": params });
        rpc::event(&talia_json::stringify(&message))
    }

    /// A message the client reads: the next heartbeat counts from it.
    fn send(&mut self, method: &str, params: Value) -> String {
        let after = Duration::from_millis(self.heartbeat_ms);
        self.heartbeat = self.around.clock.sleep(after);
        Self::notification(method, params)
    }

    fn active(&mut self, truncated: bool) -> String {
        let params = json!({
            "_meta": self.about(), "cursor": self.cursor,
            "truncated": truncated, "heartbeatMs": self.heartbeat_ms,
        });
        self.send("active", params)
    }

    /// The last two messages: why, and the request's result.
    fn last(&self, why: Option<RpcFailure>) -> String {
        let mut last = String::new();
        if let Some(why) = why {
            let error = serde_json::to_value(why).unwrap_or_default();
            let params = json!({ "_meta": self.about(), "error": error });
            last = Self::notification("terminated", params);
        }
        let mut meta = Map::new();
        let info = self.around.server_info.clone();
        meta.insert("io.modelcontextprotocol/serverInfo".to_owned(), info);
        let subscription = "io.modelcontextprotocol/subscriptionId".to_owned();
        meta.insert(subscription, self.id.clone());
        let result = json!({ "_meta": meta, "resultType": "complete" });
        let result = talia_json::stringify(&result);
        last.push_str(&rpc::event(&rpc::success(&self.id, &result)));
        last
    }

    /// The next bytes, and whether more may follow them.
    async fn next(&mut self) -> (String, bool) {
        loop {
            let next = tokio::select! {
                biased;
                () = &mut self.around.revoked => Next::Revoked,
                item = self.items.next() => Next::Item(item),
                () = &mut self.heartbeat => Next::Heartbeat,
                () = &mut self.keepalive => Next::Keepalive,
            };
            return match next {
                Next::Revoked => {
                    let why = RpcFailure::new(FORBIDDEN, "Access revoked")
                        .with_data(json!({ "reason": "Access revoked" }));
                    (self.last(Some(why)), false)
                }
                Next::Item(None) => (self.last(None), false),
                Next::Item(Some(Item::Position(cursor))) => {
                    self.cursor = cursor;
                    continue;
                }
                Next::Item(Some(Item::Gap(cursor))) => {
                    self.cursor = cursor;
                    (self.active(true), true)
                }
                Next::Item(Some(Item::Milestone(positioned))) => {
                    self.cursor = positioned.cursor.clone();
                    let mut params = occurrence(self.kind, &positioned);
                    params.insert("cursor".to_owned(), positioned.cursor.into());
                    params.insert("_meta".to_owned(), self.about());
                    (self.send("event", params.into()), true)
                }
                Next::Heartbeat => {
                    let params = json!({ "_meta": self.about(), "cursor": self.cursor });
                    (self.send("heartbeat", params), true)
                }
                Next::Keepalive => {
                    self.keepalive = self.around.clock.sleep(self.around.keepalive);
                    (": keepalive\n\n".to_owned(), true)
                }
            };
        }
    }
}

/// `events/stream`. A refusal is a stream too, of one message.
pub(crate) fn stream(
    hub: Option<&Arc<Hub>>,
    caller: &Caller,
    id: &Value,
    params: &Value,
    around: Surroundings,
) -> Response {
    let subscribed = (|| {
        let wanted = Wanted::read(params)?;
        let suggested = count(params, "heartbeatMs", 0)?;
        let (hub, kind) = named(hub, caller, wanted.name)?;
        let followed = hub.follow(wanted.from(kind)?);
        Ok::<_, RpcFailure>((followed, kind, suggested))
    })();
    let (followed, kind, suggested) = match subscribed {
        Ok(subscribed) => subscribed,
        Err(refused) => return rpc::events(&[rpc::failure(id, &refused)]),
    };
    let heartbeat_ms = suggested
        .unwrap_or(DEFAULT_HEARTBEAT_MS)
        .clamp(MIN_HEARTBEAT_MS, MAX_HEARTBEAT_MS);
    let stop = around.stop.clone();
    let mut push = Push {
        heartbeat: around.clock.sleep(Duration::from_millis(heartbeat_ms)),
        keepalive: around.clock.sleep(around.keepalive),
        around,
        id: id.clone(),
        kind,
        items: followed.items,
        cursor: followed.cursor,
        heartbeat_ms,
    };
    let first = push.active(followed.truncated);
    let rest = stream::unfold(Some(push), |push| async move {
        let mut push = push?;
        let (bytes, more) = push.next().await;
        Some((bytes, more.then_some(push)))
    });
    let events = stream::once(async { first })
        .chain(rest)
        .take_until(stop.cancelled_owned());
    let body = Body::from_stream(events.map(Ok::<_, std::convert::Infallible>));
    rpc::with_type(StatusCode::OK, rpc::EVENT_STREAM, body)
}
