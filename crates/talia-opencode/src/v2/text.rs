//! Titles, branch names, commit messages and pull request texts with OpenCode 2
//! (`server/v2/textGeneration.ts`): a session of its own for each question,
//! whose answer arrives on the event stream. Everything it wants to do is asked
//! for and refused, since free models turn down a session that may not even
//! ask. The session is removed again, also when the question fails or is given
//! up.

use std::sync::Arc;
use std::time::Duration;

use hyper::Method;
use indexmap::IndexMap;
use serde_json::{Value, json};
use talia_kernel::TextQuestion;
use talia_prims::{Clock, js, timeout};

use super::server::Connection;
use crate::adapter::Instance;
use crate::catalog::DEFAULT_VARIANT;
use crate::client::Events;
use crate::session::{option_of, parse_model};
use crate::text::{Tools, operation};

/// `GENERATION_TIMEOUT`
const LIMIT: Duration = Duration::from_secs(180);
/// `SUBSCRIPTION_TIMEOUT`
const SUBSCRIPTION_LIMIT: Duration = Duration::from_secs(10);
/// `SILENT_STREAM_TIMEOUT`: heartbeats come every 10 to 15 seconds.
const SILENCE: Duration = Duration::from_secs(45);
/// For the interrupt and for the removal.
const CLEANUP_LIMIT: Duration = Duration::from_secs(5);

/// Upstream's `detail` for whatever went wrong on the way. The causes are not
/// told: they can carry what the server or the provider said.
const FAILED: &str = "OpenCode text generation failed.";
const LOST: &str = "The OpenCode event stream was lost.";

fn failed<E>(_: E) -> String {
    FAILED.to_owned()
}

/// Whether the instance is an OpenCode 2, asked now if no check has been.
pub(crate) async fn speaks_it(instance: &Instance) -> bool {
    if instance.probed_version().is_none() {
        instance.probe().await;
    }
    instance.is_second()
}

fn session_path(session: &str) -> String {
    let session = js::encode_uri_component(session).unwrap_or_default();
    format!("/api/session/{session}")
}

/// The session of one question, removed when the question is over or dropped.
struct Session {
    connection: Arc<Connection>,
    id: String,
    clock: Arc<dyn Clock>,
    removed: bool,
}

async fn remove(connection: Arc<Connection>, path: String, clock: Arc<dyn Clock>) {
    let removal = connection.api.send(Method::DELETE, &path, None);
    if !matches!(timeout(&*clock, CLEANUP_LIMIT, removal).await, Some(Ok(_))) {
        tracing::warn!("Failed to remove the session of an OpenCode text generation.");
    }
}

impl Session {
    async fn interrupt(&self) {
        let path = format!("{}/interrupt", session_path(&self.id));
        let stopped = self.connection.api.send(Method::POST, &path, None);
        let _ = timeout(&*self.clock, CLEANUP_LIMIT, stopped).await;
    }

    async fn close(mut self) {
        let connection = Arc::clone(&self.connection);
        remove(connection, session_path(&self.id), Arc::clone(&self.clock)).await;
        self.removed = true;
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.removed {
            return;
        }
        // The connection keeps talia's server up until the session is gone.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let connection = Arc::clone(&self.connection);
            let clock = Arc::clone(&self.clock);
            runtime.spawn(remove(connection, session_path(&self.id), clock));
        }
    }
}

/// What a failed execution is told as (`failedExecutionDetail`).
fn failed_execution(kind: &str, status: Option<u64>) -> String {
    let limit = matches!(
        kind,
        "provider.rate-limit"
            | "provider.go-limit"
            | "provider.chatgpt-limit"
            | "provider.chatgpt-workspace-limit"
            | "provider.budget-limit"
            | "provider.model-budget-limit"
    );
    let detail = match (kind, status) {
        ("provider.free-limit", _) => {
            "OpenCode's free usage limit was reached. Connect a provider in OpenCode or switch models."
        }
        ("provider.auth" | "provider.go-access", _) | (_, Some(401 | 403)) => {
            "The model provider rejected the credentials. Check the provider's sign-in or API key in OpenCode."
        }
        _ if limit || status == Some(429) => {
            "The model provider's usage or rate limit was reached. Try again later."
        }
        ("provider.no-route", _) => "The selected model is not available. Choose another model.",
        ("aborted", _) => "OpenCode stopped the generation.",
        (_, Some(status)) => {
            return format!("The model provider failed the request (HTTP {status}).");
        }
        _ => "OpenCode could not generate the text.",
    };
    detail.to_owned()
}

/// The images OpenCode reads itself, by their paths. Reads the disk.
fn files(attachments: &[Value], dir: &std::path::Path) -> Vec<Value> {
    attachments
        .iter()
        .filter(|item| item["type"] == "image")
        .filter(|item| {
            let mime = item["mimeType"].as_str().unwrap_or_default();
            matches!(
                js::to_lower_case(mime).as_str(),
                "image/png" | "image/jpeg" | "image/gif" | "image/webp"
            )
        })
        .filter_map(|item| {
            let attachment = serde_json::from_value(item.clone()).ok()?;
            let path = talia_claude::prompt::attachment_path(&attachment, dir)?;
            let url = url::Url::from_file_path(path.exists().then_some(path)?).ok()?;
            Some(json!({ "uri": url.as_str(), "name": item["name"] }))
        })
        .collect()
}

/// The body that creates the session of a question.
fn session_of(question: &TextQuestion, tools: Tools) -> Result<Value, String> {
    let selection = &question.selection;
    let Some((provider, name)) = parse_model(selection.model.as_str()) else {
        return Err("OpenCode model selection must use the 'provider/model' format.".to_owned());
    };
    let mut model = json!({ "id": name, "providerID": provider });
    let variant = option_of(selection, "variant").filter(|it| it != DEFAULT_VARIANT);
    if let Some(variant) = variant {
        model["variant"] = json!(variant);
    }
    let effect = match tools {
        Tools::MayRead => "ask",
        Tools::None => "deny",
    };
    Ok(json!({
        "title": format!("T3 Code {}", operation(question.schema)),
        "model": model,
        "location": {"directory": question.cwd},
        "permissions": [{"action": "*", "resource": "*", "effect": effect}],
    }))
}

/// The text the model answered with.
pub(crate) async fn write(
    instance: &Instance,
    question: &TextQuestion,
    tools: Tools,
) -> Result<String, String> {
    let connected = instance.v2.connect(&question.cwd, &instance.env).await;
    let connection = Arc::new(connected.map_err(failed)?);
    let body = session_of(question, tools)?;
    let clock = Arc::clone(&instance.host.env.clock);
    // A server somebody else runs may not share the attachments' folder.
    let files = if connection.external {
        Vec::new()
    } else {
        let attachments = question.attachments.clone();
        let dir = instance.host.attachments_dir.clone();
        let read = tokio::task::spawn_blocking(move || files(&attachments, &dir));
        read.await.unwrap_or_default()
    };
    // Subscribed first: the stream keeps nothing, and the reply arrives on it.
    let events = connection.api.events();
    let events = timeout(&*clock, SUBSCRIPTION_LIMIT, events).await;
    let mut events = events.ok_or_else(|| FAILED.to_owned())?.map_err(failed)?;

    let mut prompt = json!({ "text": question.prompt });
    if !files.is_empty() {
        prompt["files"] = Value::Array(files);
    }
    let mut session = None;
    // The limit covers the requests too: either can stall while the stream
    // stays connected.
    let generated = async {
        let created = connection
            .api
            .send(Method::POST, "/api/session", Some(&body))
            .await;
        let created = created.map_err(failed)?;
        let id = created["data"]["id"].as_str().ok_or_else(|| failed(()))?;
        let path = format!("{}/prompt", session_path(id));
        session = Some(Session {
            connection: Arc::clone(&connection),
            id: id.to_owned(),
            clock: Arc::clone(&clock),
            removed: false,
        });
        let sent = async {
            let sent = connection.api.send(Method::POST, &path, Some(&prompt));
            sent.await.map_err(failed)
        };
        let heard = async { Ok(listen(&connection, &mut events, id, &*clock).await) };
        let (_, outcome) = tokio::try_join!(sent, heard)?;
        outcome
    };
    let generated = timeout(&*clock, LIMIT, generated).await;
    let written = match generated {
        Some(written) => written,
        None => {
            if let Some(session) = &session {
                session.interrupt().await;
            }
            Err("OpenCode did not finish generating in time.".to_owned())
        }
    };
    if let Some(session) = session {
        session.close().await;
    }
    let text = written?;
    if text.is_empty() {
        return Err("OpenCode returned empty output.".to_owned());
    }
    Ok(text)
}

/// Waits for the end of the session's execution, and refuses what it asks for.
async fn listen(
    connection: &Connection,
    events: &mut Events,
    session: &str,
    clock: &dyn Clock,
) -> Result<String, String> {
    // By reply and part, in the order they were first told.
    let mut texts = IndexMap::new();
    loop {
        let heard = timeout(clock, SILENCE, events.next()).await;
        let Some(Some(Ok(event))) = heard else {
            return Err(LOST.to_owned());
        };
        let data = &event["data"];
        if data["sessionID"] != session {
            continue;
        }
        match event["type"].as_str() {
            Some("session.text.ended") => {
                if let Some(text) = data["text"].as_str() {
                    let part = format!("{}:{}", data["assistantMessageID"], data["ordinal"]);
                    texts.insert(part, text.to_owned());
                }
            }
            Some("permission.asked") => {
                let id = data["id"].as_str().unwrap_or_default();
                let id = js::encode_uri_component(id).unwrap_or_default();
                let path = format!("{}/permission/{id}/reply", session_path(session));
                let refusal = json!({
                    "decision": "reject",
                    "message": "Tools are not available while generating text.",
                });
                let sent = connection.api.send(Method::POST, &path, Some(&refusal));
                if sent.await.is_err() {
                    tracing::warn!("Could not refuse what an OpenCode text generation asked.");
                }
            }
            Some("session.execution.succeeded") => {
                let joined = texts.into_values().collect::<Vec<_>>().join("\n");
                return Ok(js::trim(&joined).to_owned());
            }
            Some("session.execution.failed") => {
                return Err(match data["error"]["type"].as_str() {
                    Some(kind) => failed_execution(kind, data["error"]["status"].as_u64()),
                    None => "OpenCode ended the generation in a way this version cannot read."
                        .to_owned(),
                });
            }
            Some("session.execution.interrupted") => {
                return Err("OpenCode stopped the generation.".to_owned());
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Value {
        serde_json::from_str(include_str!("../../tests/fixtures/texts2.json")).unwrap()
    }

    #[test]
    fn a_failed_execution_is_told_as_upstream_tells_it() {
        for case in fixture()["errors"].as_array().unwrap() {
            let error = &case["error"];
            let kind = error["type"].as_str().unwrap();
            let told = failed_execution(kind, error["status"].as_u64());
            assert_eq!(told, case["detail"], "{error}");
        }
    }

    #[test]
    fn a_server_talia_started_reads_the_images_upstream_names() {
        let fixture = fixture();
        let dir = tempfile::tempdir().unwrap();
        let attachments = fixture["images"]["attachments"].as_array().unwrap();
        // The one upstream finds, where talia keeps it.
        let shot = serde_json::from_value(attachments[0].clone()).unwrap();
        let path = talia_claude::prompt::attachment_path(&shot, dir.path()).unwrap();
        std::fs::write(&path, "not looked into").unwrap();
        let found = files(attachments, dir.path());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["name"], fixture["images"]["files"][0]["name"]);
        let url = url::Url::from_file_path(&path).unwrap();
        assert_eq!(found[0]["uri"], url.as_str());
    }
}
