//! What a signed-in client says of a request in its headers
//! (`McpInvocationContext.ts`, `McpHttpServer.ts`). They are headers because
//! older versions refuse arguments they do not know.

use axum::http::HeaderMap;
use serde_json::{Value, json};
use talia_auth::McpClient;
use talia_contracts::OrchestrationV2LinkedSender;
use talia_model::{ProviderInteractionMode, RuntimeMode};
use talia_prims::js;

use crate::caller::OutsideClient;

/// When the link's session now ends; an answer has it.
pub(crate) const EXPIRES_AT: &str = "t3-link-expires-at";
const MODE_LIMIT: &str = "t3-mode-limit";
const SENDER_THREAD: &str = "t3-sender-thread";
const LINK_LABEL: &str = "t3-link-label";
const QUESTION_CURSOR: &str = "t3-question-cursor";
/// The bound of a client's name at registration.
const LABEL_MAX: usize = 100;

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

/// `parseModeLimit`: `<runtimeMode>/<interactionMode>`.
fn mode_limit(text: &str) -> Option<(RuntimeMode, ProviderInteractionMode)> {
    let (runtime, interaction) = js::trim(text).split_once('/')?;
    Some((
        serde_json::from_value(runtime.into()).ok()?,
        serde_json::from_value(interaction.into()).ok()?,
    ))
}

/// `<environmentId>/<threadId>/<title>`, each encoded for a URI.
fn sender(text: &str) -> Option<Value> {
    let parts: Vec<&str> = js::trim(text).split('/').collect();
    let [environment, thread, title] = parts[..] else {
        return None;
    };
    let sender = json!({
        "environmentId": js::decode_uri_component(environment).ok()?,
        "threadId": js::decode_uri_component(thread).ok()?,
        "title": js::decode_uri_component(title).ok()?,
    });
    let sender: OrchestrationV2LinkedSender = serde_json::from_value(sender).ok()?;
    serde_json::to_value(sender).ok()
}

/// The environment's name as it is now. A rename there reaches here this way.
fn label(text: &str) -> Option<String> {
    let text = js::decode_uri_component(text).ok()?;
    let label: String = js::trim(&text).chars().take(LABEL_MAX).collect();
    (!label.is_empty()).then_some(label)
}

/// `None` when the mode limit cannot be read: the call would run with more
/// than the agent that asked has. The other headers only lose what they say,
/// and only a link is heard in them: they speak for a thread elsewhere.
pub(crate) fn client(headers: &HeaderMap, signed_in: McpClient) -> Option<OutsideClient> {
    let narrowed_to = match headers.get(MODE_LIMIT) {
        Some(value) => Some(mode_limit(value.to_str().ok()?)?),
        None => None,
    };
    let McpClient {
        caller: session,
        linked,
    } = signed_in;
    let said = |name| header(headers, name).filter(|_| linked);
    Some(OutsideClient {
        namespace: format!("client:{}", session.session_id),
        label: said(LINK_LABEL).and_then(label).unwrap_or(session.label),
        access: session.access,
        narrowed_to,
        sender: said(SENDER_THREAD).and_then(sender),
        question_cursor: said(QUESTION_CURSOR).map(str::to_owned),
        session_id: session.session_id,
        linked,
    })
}
