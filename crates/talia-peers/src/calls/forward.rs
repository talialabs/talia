//! Tool calls that name a linked environment (`PeerForwarding.ts`).

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use talia_contracts_rpc::{AuthMcpClientAccess as Access, PeerLink};
use talia_kernel::{AgentToolFailure, LinkedCall, LinkedEnvironment, LinkedEnvironments};

use super::client::{Call, Client, failure};
use super::upload;
use crate::links::Failure;
use crate::requests::Requests;
use crate::transport::encoded;

const DEFAULT_WAIT_MS: f64 = 30_000.0;
const MAX_WAIT_MS: f64 = 45_000.0;
/// `Number.MAX_SAFE_INTEGER`: no item comes after it.
const LAST_POSITION: i64 = 9_007_199_254_740_991;

fn storage(failed: &Failure) -> AgentToolFailure {
    failure("orchestration_error", failed.message.clone())
}

fn runtime_rank(mode: &str) -> Option<u8> {
    Some(match mode {
        "approval-required" => 0,
        "auto-accept-edits" => 1,
        "auto" => 2,
        "full-access" => 3,
        _ => return None,
    })
}

/// All callers here are one session there. The key of a retry is hashed with
/// its caller, so two agents that use the same one do not meet.
pub(crate) fn scoped_request_id(namespace: &str, key: &str) -> String {
    let mut id = "fwd:".to_owned();
    for byte in Sha256::digest(format!("{namespace}\n{key}")) {
        // Writing to a `String` does not fail.
        let _ = write!(id, "{byte:02x}");
    }
    id
}

/// Whether an older environment refused a read for its `beforePosition`.
fn refuses_before_position(refused: &AgentToolFailure) -> bool {
    let listed = || {
        let rest = refused
            .message
            .strip_prefix("Invalid parameters for tool 't3_thread_read': Unknown argument")?;
        let rest = rest.strip_prefix('s').unwrap_or(rest).strip_prefix(' ')?;
        let (listed, _) = rest.split_once(". Accepted arguments: ")?;
        Some(listed.split(", ").any(|name| name == "\"beforePosition\""))
    };
    refused.code == "invalid_request" && listed() == Some(true)
}

/// See the module.
pub(crate) struct Forward {
    pub client: Arc<Client>,
    pub requests: Arc<Requests>,
}

impl Forward {
    async fn stored(&self, environment: &str) -> Result<Option<PeerLink>, AgentToolFailure> {
        let link = self.client.links.get(environment).await;
        link.map_err(|failed| storage(&failed))
    }

    /// The other environment refuses such a mode too, but as broader than its
    /// caller's, which misleads when the caller here is broader.
    async fn within_link(&self, environment: &str, mode: &str) -> Result<(), AgentToolFailure> {
        let Some(asked) = runtime_rank(mode) else {
            return Ok(());
        };
        let link = self.stored(environment).await?;
        let Some(link) = link.filter(|link| link.expires_at > self.client.links.now()) else {
            return Ok(());
        };
        let access = encoded(&link.access);
        let access = access.as_str().unwrap_or_default();
        if link.access == Access::ReadOnly || runtime_rank(access) >= Some(asked) {
            return Ok(());
        }
        Err(failure(
            "runtime_mode_escalation_denied",
            format!(
                "Linked environment \"{}\" was linked with {access} access, so work there cannot run in {mode}. Omit runtimeMode to run it at a mode up to {access}, or link it again with broader access.",
                link.label
            ),
        ))
    }

    async fn send(
        &self,
        call: &LinkedCall,
        arguments: Map<String, Value>,
    ) -> Result<Value, AgentToolFailure> {
        let follower = call.follower.as_ref();
        let call = Call {
            environment: &call.environment_id,
            tool: &call.tool,
            arguments,
            runtime_mode: call.runtime_mode,
            interaction_mode: call.interaction_mode,
            sender: call.sender.as_ref(),
            question_cursor: follower.and_then(|it| it.question_cursor.as_deref()),
        };
        self.client.call(call).await
    }
}

#[async_trait]
impl LinkedEnvironments for Forward {
    async fn call(&self, call: LinkedCall) -> Result<Value, AgentToolFailure> {
        let mut arguments = call.arguments.clone();
        if let Some(mode) = arguments.get("runtimeMode").and_then(Value::as_str) {
            self.within_link(&call.environment_id, mode).await?;
        }
        let attached = arguments.get("attachments").and_then(Value::as_array);
        if attached.is_some_and(|attached| !attached.is_empty()) {
            // A pending upload is a file here.
            return Err(failure(
                "invalid_request",
                "A launch in a linked environment cannot carry attachments yet.",
            ));
        }
        if let Some(key) = arguments.get("clientRequestId").and_then(Value::as_str) {
            let scoped = scoped_request_id(&call.request_namespace, key);
            arguments.insert("clientRequestId".to_owned(), scoped.into());
        }
        match call.tool.as_str() {
            "t3_thread_wait" => {
                let asked = arguments.get("timeoutMs").and_then(Value::as_f64);
                let limit = asked.unwrap_or(DEFAULT_WAIT_MS).clamp(1.0, MAX_WAIT_MS);
                arguments.insert("timeoutMs".to_owned(), json!(limit));
                self.send(&call, arguments).await
            }
            // Without a cursor older environments begin at the oldest item.
            // One that knows the cursor gives the newest page.
            "t3_thread_read"
                if call.follower.is_none()
                    && !arguments.contains_key("afterPosition")
                    && !arguments.contains_key("beforePosition") =>
            {
                let mut newest = arguments.clone();
                newest.insert("beforePosition".to_owned(), LAST_POSITION.into());
                match self.send(&call, newest).await {
                    Err(refused) if refuses_before_position(&refused) => {
                        self.send(&call, arguments).await
                    }
                    answered => answered,
                }
            }
            _ => self.send(&call, arguments).await,
        }
    }

    async fn list(&self) -> Result<Vec<Value>, AgentToolFailure> {
        let links = self.client.links.list().await;
        let links = links.map_err(|failed| storage(&failed))?;
        let rows = links.iter().map(|link| {
            json!({
                "environmentId": link.environment_id,
                "label": link.label,
                "status": link.status,
                "access": link.access,
                "expiresAt": link.expires_at,
                "lastError": link.last_error,
            })
        });
        Ok(rows.collect())
    }

    async fn find(
        &self,
        environment_id: &str,
    ) -> Result<Option<LinkedEnvironment>, AgentToolFailure> {
        let link = self.stored(environment_id).await?;
        let found = link.map(|link| {
            let access = serde_json::from_value(encoded(&link.access));
            let access = access.map_err(|error| failure("orchestration_error", error.to_string()));
            access.map(|access| LinkedEnvironment {
                label: link.label,
                access,
            })
        });
        found.transpose()
    }

    async fn waits_by_run(&self, environment_id: &str) -> Result<bool, AgentToolFailure> {
        let peer = self.client.links.resolve(environment_id).await;
        let peer = peer.map_err(|failed| storage(&failed))?;
        Ok(peer.capabilities.run_scoped_thread_wait == Some(true))
    }

    async fn unlink(&self, environment_id: &str) -> Result<Value, AgentToolFailure> {
        let environment = serde_json::from_value(environment_id.into());
        let environment =
            environment.map_err(|error| failure("invalid_request", error.to_string()))?;
        let links = self.client.links.clone();
        // Runs to its end when the agent leaves, as from the web app.
        let removed = tokio::spawn(async move { links.unlink(&environment).await }).await;
        let removed = removed.map_err(|error| failure("orchestration_error", error.to_string()))?;
        Ok(encoded(&removed.map_err(|failed| storage(&failed))?))
    }

    async fn upload(
        &self,
        environment_id: &str,
        relative_url: &str,
        content_type: &str,
        bytes: Vec<u8>,
    ) -> Result<(u16, String), AgentToolFailure> {
        upload::send(
            &self.client.links,
            environment_id,
            relative_url,
            content_type,
            bytes,
        )
        .await
    }

    async fn ask_for_link(
        &self,
        caller: &talia_kernel::AgentCaller,
        arguments: Map<String, Value>,
    ) -> Result<Value, AgentToolFailure> {
        self.requests.ask(caller, &arguments).await
    }
}
