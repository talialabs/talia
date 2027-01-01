//! A thread of a linked environment for a client of this one
//! (`PeerThreadRelay.ts`). The stream is the owner's own subscription, passed
//! on item by item; nothing is kept once the client stops listening.

use std::time::Duration;

use async_trait::async_trait;
use http_body_util::BodyExt as _;
use hyper::body::{Bytes, Incoming};
use hyper::{HeaderMap, Method, Response, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use talia_app::{RpcError, RpcRequest, RpcSink, Streaming};
use talia_contracts_rpc::{DateTimeUtc, PeerLinkThreadReadErrorReason as Why};
use talia_schema::Schema;

use super::{EXPIRES_AT, HISTORY, ITEM, STREAM, snapshot_hash};
use crate::links::{Failure, PeerLinks, Reason, probe_timeout};
use crate::transport::{Body, bearer};

/// The owner sends a heartbeat every 20 seconds: a stream this quiet has lost
/// its connection without closing it.
const SILENCE: Duration = Duration::from_secs(75);

/// `PeerLinkThreadReadError`.
#[derive(Debug)]
pub(crate) struct NotRead {
    why: Why,
    label: Option<String>,
    message: String,
    /// Upstream also names its own errors here; talia only a status.
    cause: Option<String>,
}

impl From<NotRead> for RpcError {
    fn from(error: NotRead) -> Self {
        let mut value = json!({
            "_tag": "PeerLinkThreadReadError",
            "reason": error.why,
            "label": error.label,
            "message": error.message,
        });
        if let Some(cause) = error.cause {
            value["cause"] = cause.into();
        }
        Self::Fail(value)
    }
}

fn not_read(why: Why, label: &str, message: String) -> NotRead {
    NotRead {
        why,
        label: Some(label.to_owned()),
        message,
        cause: None,
    }
}

fn unreachable(label: &str) -> NotRead {
    not_read(Why::Unreachable, label, format!("{label} did not answer."))
}

fn from_link(failure: Failure, label: &str) -> NotRead {
    let why = match failure.reason {
        Reason::UnknownLink => Why::UnknownLink,
        Reason::Expired => Why::Expired,
        Reason::Incompatible => Why::Incompatible,
        _ => Why::Unreachable,
    };
    not_read(why, label, failure.message)
}

fn from_status(status: u16, code: Option<&str>, label: &str) -> NotRead {
    match (status, code) {
        (404, Some("thread_not_found")) => {
            let message = format!("That thread is no longer on {label}.");
            not_read(Why::ThreadNotFound, label, message)
        }
        // An address that stopped serving the route, as after a downgrade.
        (404, _) => not_read(
            Why::Incompatible,
            label,
            format!(
                "{label} runs a T3 Code version that does not share its threads over a link. \
                 Update it to read its threads from here."
            ),
        ),
        (401 | 403, Some("linked_environments_off")) => not_read(
            Why::Rejected,
            label,
            format!(
                "{label} has linked environments turned off. If it runs an older T3 Code version, \
                 update it or turn them on in its Settings → Labs."
            ),
        ),
        (401 | 403, _) => not_read(
            Why::Rejected,
            label,
            format!(
                "{label} refused the read. Its link may have been revoked there; link it again."
            ),
        ),
        _ => NotRead {
            cause: Some(format!("HTTP {status}")),
            ..unreachable(label)
        },
    }
}

struct Opened {
    label: String,
    response: Response<Incoming>,
    /// How long the rest of an answer that is no stream may take.
    limit: Duration,
}

#[derive(Deserialize)]
struct Refusal {
    error: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Named {
    environment_id: String,
    thread_id: String,
}

fn named(payload: &Value) -> Result<Named, RpcError> {
    Named::deserialize(payload).map_err(|error| RpcError::Die(error.to_string()))
}

fn address(origin: &str, route: &str, thread: &str, more: &[(&str, &str)]) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.append_pair("thread", thread).extend_pairs(more);
    format!("{origin}{route}?{}", query.finish())
}

fn schema(name: &str) -> Result<Schema, RpcError> {
    talia_schema::schema(name).ok_or_else(|| RpcError::Die(format!("no schema {name}")))
}

/// Reads and writes `text` as this version's contract does: what it does not
/// know is left out, and compact ids are written out.
async fn through(
    schema: Schema,
    text: String,
    change: impl FnOnce(&str, Value) -> Option<Value> + Send + 'static,
) -> Option<Value> {
    let work = move || {
        let decoded = schema.decode(&talia_json::from_str(&text).ok()?).ok()?;
        schema.encode(&change(&text, decoded)?).ok()
    };
    tokio::task::spawn_blocking(work).await.ok().flatten()
}

impl PeerLinks {
    async fn open_thread(
        &self,
        on: &Named,
        route: &str,
        more: &[(&str, &str)],
    ) -> Result<Opened, NotRead> {
        let unnamed = |why, message: &str| NotRead {
            why,
            label: None,
            message: message.to_owned(),
            cause: None,
        };
        let environment = on.environment_id.as_str();
        let link = self.get(environment).await.map_err(|_| {
            let message = "This environment could not read its links.";
            unnamed(Why::Unreachable, message)
        })?;
        let link = link.ok_or_else(|| {
            let message = "This environment is no longer linked to the one this thread is on.";
            unnamed(Why::UnknownLink, message)
        })?;
        let label = link.label;
        let peer = self.resolve(environment).await;
        let peer = peer.map_err(|failure| from_link(failure, &label))?;
        if peer.capabilities.link_thread_stream != Some(true) {
            return Err(from_status(404, None, &label));
        }
        let limit = probe_timeout(&peer.url);
        let url = address(&peer.url, route, &on.thread_id, more);
        let headers = bearer(&peer.token).ok_or_else(|| unreachable(&label))?;
        let asked = self
            .transport()
            .open(Method::GET, &url, headers, Body::None);
        // Only the head: an open stream is as quiet as its thread.
        let response = self.within(limit, asked).await;
        let Some(Ok(response)) = response else {
            return Err(unreachable(&label));
        };
        if response.status() != StatusCode::OK {
            let status = response.status().as_u16();
            let body = self.within(limit, crate::transport::read(response)).await;
            let refusal = body
                .and_then(Result::ok)
                .and_then(|reply| reply.json::<Refusal>());
            let code = refusal.as_ref().map(|refusal| refusal.error.as_str());
            let failure = from_status(status, code, &label);
            let gone = matches!(failure.why, Why::ThreadNotFound);
            let said = (!gone).then_some(failure.message.as_str());
            self.record_outcome(environment, said).await;
            return Err(failure);
        }
        self.record_outcome(environment, None).await;
        self.renewed(environment, response.headers()).await;
        Ok(Opened {
            label,
            response,
            limit,
        })
    }

    /// Notes until when the answer says the link now holds.
    pub(crate) async fn renewed(&self, environment: &str, headers: &HeaderMap) {
        let until = headers
            .get(EXPIRES_AT)
            .and_then(|value| value.to_str().ok())
            .and_then(|text| DateTimeUtc::parse(text).ok());
        if let Some(until) = until {
            self.record_expiry(environment, until).await;
        }
    }

    async fn read_thread(
        &self,
        on: &Named,
        route: &str,
        more: &[(&str, &str)],
        contract: &str,
    ) -> Result<Value, RpcError> {
        let schema = schema(contract)?;
        let opened = self.open_thread(on, route, more).await?;
        let failed = || unreachable(&opened.label);
        let body = crate::transport::read(opened.response);
        let reply = self.within(opened.limit, body).await;
        let Some(Ok(reply)) = reply else {
            return Err(failed().into());
        };
        let text = String::from_utf8(reply.body).map_err(|_| failed())?;
        let value = through(schema, text, |_, value| Some(value)).await;
        Ok(value.ok_or_else(failed)?)
    }

    pub(crate) async fn thread_history(&self, payload: &Value) -> Result<Value, RpcError> {
        let cursor = payload["cursor"].as_str().unwrap_or_default();
        let mut more = vec![("cursor", cursor), ("compactIds", "1")];
        // Upstream has this for the stream only. Its web app does not ask, and gets what it got; an
        // owner that does not know it sends the page whole.
        if payload["acceptCompactItemBodies"] == true {
            more.push(("compactItemBodies", "1"));
        }
        let contract = "OrchestrationV2ThreadHistoryPage";
        self.read_thread(&named(payload)?, HISTORY, &more, contract)
            .await
    }

    pub(crate) async fn thread_item(&self, payload: &Value) -> Result<Value, RpcError> {
        let item = payload["itemId"].as_str().unwrap_or_default();
        let contract = "OrchestrationV2GetTurnItemResult";
        self.read_thread(&named(payload)?, ITEM, &[("item", item)], contract)
            .await
    }

    async fn relay(&self, payload: &Value, out: &mut dyn RpcSink) -> Result<(), RpcError> {
        let schema = schema("OrchestrationV2ThreadStreamItem")?;
        // Left out by older clients, null for a first read.
        let asks = payload.get("ifSnapshotMatches").is_some();
        let held = payload["ifSnapshotMatches"].as_str().map(str::to_owned);
        let mut more = Vec::new();
        more.extend(held.as_deref().map(|hash| ("ifSnapshotMatches", hash)));
        for (accepts, name) in [
            ("acceptCompactTurnItems", "compactTurnItems"),
            ("acceptDedupedBodies", "dedupeBodies"),
            ("acceptTextDeltas", "textDeltas"),
            ("acceptCompactItemBodies", "compactItemBodies"),
        ] {
            if payload[accepts] == true {
                more.push((name, "1"));
            }
        }
        more.push(("compactIds", "1"));
        let opened = self.open_thread(&named(payload)?, STREAM, &more).await?;
        let lost = || unreachable(&opened.label);
        let mut body = opened.response.into_body();
        let mut events = Events::default();
        loop {
            // The end of the stream is a failure too: the client asks again.
            let frame = self.within(SILENCE, body.frame()).await;
            let Some(Some(Ok(frame))) = frame else {
                return Err(lost().into());
            };
            let Ok(bytes) = frame.into_data() else {
                continue;
            };
            let mut items = Vec::new();
            for text in events.push(&bytes).ok_or_else(lost)? {
                let held = held.clone();
                let change = move |text: &str, mut item: Value| {
                    if item["kind"] == "unknown-event" {
                        return None;
                    }
                    if asks && item["kind"] == "snapshot" {
                        // An older owner still sends its whole snapshot.
                        let hash = snapshot_hash(text);
                        if held.as_ref() == Some(&hash) {
                            return Some(json!({ "kind": "synchronized" }));
                        }
                        item["snapshotHash"] = hash.into();
                    }
                    Some(item)
                };
                items.extend(through(schema, text, change).await);
            }
            if !items.is_empty() {
                out.send(items).await?;
            }
        }
    }
}

/// The handler of `peerLinks.subscribeThread`.
pub(crate) struct Relay(pub PeerLinks);

#[async_trait]
impl Streaming for Relay {
    async fn run(&self, request: RpcRequest, out: &mut dyn RpcSink) -> Result<(), RpcError> {
        tokio::select! {
            () = request.cancelled.cancelled() => Err(RpcError::Interrupted),
            relayed = Box::pin(self.0.relay(&request.payload, out)) => relayed,
        }
    }
}

/// More than any snapshot; a line that never ends would fill the memory.
const MAX_EVENT: usize = 64 * 1024 * 1024;

/// The data of server-sent events, as the bytes come.
#[derive(Default)]
struct Events {
    line: Vec<u8>,
    data: Option<String>,
    /// The last byte was a carriage return, which a line feed may complete.
    returned: bool,
}

impl Events {
    /// `None` when it is no such stream.
    fn push(&mut self, bytes: &Bytes) -> Option<Vec<String>> {
        let mut found = Vec::new();
        for &byte in bytes {
            let completes = std::mem::take(&mut self.returned) && byte == b'\n';
            match byte {
                _ if completes => {}
                b'\n' | b'\r' => {
                    self.returned = byte == b'\r';
                    let line = String::from_utf8(std::mem::take(&mut self.line)).ok()?;
                    found.extend(self.take(&line));
                }
                _ => self.line.push(byte),
            }
        }
        let held = self.data.as_ref().map_or(0, String::len);
        (self.line.len() + held <= MAX_EVENT).then_some(found)
    }

    fn take(&mut self, line: &str) -> Option<String> {
        if line.is_empty() {
            return self.data.take();
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        if field == "data" {
            let value = value.strip_prefix(' ').unwrap_or(value);
            match &mut self.data {
                Some(data) => {
                    data.push('\n');
                    data.push_str(value);
                }
                None => self.data = Some(value.to_owned()),
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_come_in_any_pieces() {
        let text =
            "\r\n: ping\r\n\r\ndata: {\"a\":1}\r\n\r\ndata:x\rdata: y\n\nid: 1\n\ndata: ü\n\n";
        for size in 1..text.len() {
            let mut events = Events::default();
            let mut found = Vec::new();
            for piece in text.as_bytes().chunks(size) {
                found.extend(events.push(&Bytes::copy_from_slice(piece)).unwrap());
            }
            assert_eq!(found, ["{\"a\":1}", "x\ny", "ü"], "{size}");
        }
    }
}
