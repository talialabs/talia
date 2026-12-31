//! `subscribeAuthAccess`: the pairing codes, clients and trusted devices, and
//! how they change. Upstream: `ws.ts` 1336-1378 and 2910-2991.

use std::sync::Arc;

use async_trait::async_trait;
use rusqlite::Connection;
use serde::Serialize;
use serde_json::{Value, json};
use talia_app::{Registry, RpcError, RpcRequest, RpcSink, Streaming};
use talia_contracts::ServerAuthSessionMethod as Method;
use talia_prims::DateTimeUtc;

use crate::changes::Change;
use crate::core::{CODE_ALPHABET, Core};
use crate::error::{AuthError, Result};
use crate::rows::{self, Client, Device, Link, Session};
use crate::scopes::Granted;
use crate::service::Service;

pub(crate) fn register(app: &mut Registry, service: &Arc<Service>) {
    app.stream("subscribeAuthAccess", Access(Arc::clone(service)));
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LinkView {
    id: String,
    #[serde(flatten)]
    granted: Granted,
    subject: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    created_at: DateTimeUtc,
    expires_at: DateTimeUtc,
    #[serde(skip_serializing_if = "Option::is_none")]
    connect_device_request: Option<DeviceRequest>,
}

/// A device that waits for someone to compare codes and let it in.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceRequest {
    pub verification_code: String,
    /// What it said of itself, once it did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client: Option<Client>,
}

/// A device that is let in without asking.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustedDevice {
    pub proof_key_thumbprint: String,
    pub verification_code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client: Option<Client>,
    pub approved_at: DateTimeUtc,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionView {
    session_id: String,
    subject: String,
    #[serde(flatten)]
    granted: Granted,
    method: Method,
    client: Client,
    issued_at: DateTimeUtc,
    expires_at: DateTimeUtc,
    last_connected_at: Option<DateTimeUtc>,
    connected: bool,
    current: bool,
    /// Not upstream's: it is let in while the account service is out, until then at most.
    #[serde(skip_serializing_if = "Option::is_none")]
    connect_outage_until: Option<DateTimeUtc>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    pairing_links: Vec<LinkView>,
    client_sessions: Vec<SessionView>,
    connect_devices: Vec<TrustedDevice>,
}

/// The code a waiting device and the one who approves it both see
/// (`connectDeviceVerificationCode`).
fn verification_code(thumbprint: &str) -> String {
    const BASE64URL: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut code = String::with_capacity(9);
    for (index, unit) in thumbprint.encode_utf16().take(8).enumerate() {
        if index == 4 {
            code.push('-');
        }
        let value = char::from_u32(unit.into())
            .and_then(|ch| BASE64URL.find(ch))
            .unwrap_or_default();
        code.push(char::from(CODE_ALPHABET[value % CODE_ALPHABET.len()]));
    }
    if !code.contains('-') {
        code.push('-');
    }
    code
}

/// The device that waits with `link`, if one does.
pub(crate) fn waiting(link: &mut Link) -> Option<DeviceRequest> {
    let key = link.proof_key.as_deref();
    let key = key.filter(|key| link.needs_approval && !key.is_empty())?;
    Some(DeviceRequest {
        verification_code: verification_code(key),
        client: link.requested_client.take(),
    })
}

impl From<Link> for LinkView {
    fn from(mut link: Link) -> Self {
        Self {
            connect_device_request: waiting(&mut link),
            id: link.id,
            granted: link.scopes.as_slice().into(),
            subject: link.subject,
            label: link.label,
            created_at: link.created_at,
            expires_at: link.expires_at,
        }
    }
}

impl From<Device> for TrustedDevice {
    fn from(device: Device) -> Self {
        Self {
            verification_code: verification_code(&device.proof_key),
            proof_key_thumbprint: device.proof_key,
            client: device.client,
            approved_at: device.approved_at,
        }
    }
}

fn session_view(session: Session, connected: bool, current: &str) -> SessionView {
    SessionView {
        current: session.id == current,
        session_id: session.id,
        subject: session.subject,
        granted: session.scopes.as_slice().into(),
        method: session.method,
        client: session.client,
        issued_at: session.issued_at,
        expires_at: session.expires_at,
        last_connected_at: session.last_connected_at,
        connected,
        connect_outage_until: session.without_service_until,
    }
}

fn snapshot(core: &Core, conn: &Connection, current: &str) -> Result<Snapshot> {
    let sessions = core.listed_sessions(conn)?;
    Ok(Snapshot {
        pairing_links: core
            .listed_links(conn)?
            .into_iter()
            .map(LinkView::from)
            .collect(),
        client_sessions: sessions
            .into_iter()
            .map(|(session, connected)| session_view(session, connected, current))
            .collect(),
        connect_devices: rows::devices(conn)?
            .into_iter()
            .map(TrustedDevice::from)
            .collect(),
    })
}

struct Access(Arc<Service>);

impl Access {
    async fn snapshot(&self, current: &str) -> Result<Value> {
        let current = current.to_owned();
        let snapshot = self
            .0
            .auth()?
            .read(move |core, conn| snapshot(core, conn, &current))
            .await?;
        value(&snapshot)
    }
}

fn value(view: &impl Serialize) -> Result<Value> {
    serde_json::to_value(view).map_err(|_| AuthError::Claims)
}

fn event(revision: u64, kind: &str, payload: Value) -> Value {
    json!({ "version": 1, "revision": revision, "type": kind, "payload": payload })
}

fn failed(error: &AuthError) -> RpcError {
    tracing::error!(%error, "could not read who has access");
    RpcError::Fail(json!({
        "_tag": "AuthAccessStreamError",
        "message": "Failed to list sessions.",
    }))
}

#[async_trait]
impl Streaming for Access {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let current = &request.session.session_id;
        // First, so that a change during the snapshot is sent, if twice.
        let mut changes = self
            .0
            .auth()
            .map_err(|error| failed(&error))?
            .core
            .changes
            .subscribe();
        let mut revision = 1;
        let first = self
            .snapshot(current)
            .await
            .map_err(|error| failed(&error))?;
        sink.send(vec![event(revision, "snapshot", first)]).await?;
        loop {
            let change = tokio::select! {
                change = changes.recv() => change,
                () = request.cancelled.cancelled() => return Err(RpcError::Interrupted),
            };
            let Some(change) = change else {
                return Ok(());
            };
            revision += 1;
            let (kind, payload) = match change {
                Change::LinkUpserted(link) => ("pairingLinkUpserted", value(&LinkView::from(link))),
                Change::LinkRemoved(id) => ("pairingLinkRemoved", Ok(json!({ "id": id }))),
                // Older clients know no event for a device, so all is sent again.
                Change::DevicesChanged => ("snapshot", self.snapshot(current).await),
                Change::SessionUpserted { session, connected } => (
                    "clientUpserted",
                    value(&session_view(session, connected, current)),
                ),
                Change::SessionRemoved(id) => ("clientRemoved", Ok(json!({ "sessionId": id }))),
            };
            let payload = payload.map_err(|error| failed(&error))?;
            sink.send(vec![event(revision, kind, payload)]).await?;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn both_sides_see_upstreams_verification_code() {
        let recorded: serde_json::Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/functions.json"))
                .unwrap();
        for pair in recorded["verificationCodes"].as_array().unwrap() {
            let code = super::verification_code(pair[0].as_str().unwrap());
            assert_eq!(code, pair[1], "{pair}");
        }
    }
}
