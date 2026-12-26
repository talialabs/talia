//! Titles, branch names, commit messages and pull request texts
//! (`textGeneration.ts`): one session of its own for each question, which may
//! only read and is removed once it has answered.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_kernel::{TextGenerator, TextQuestion};
use talia_model::ChatAttachment;
use talia_prims::{Clock, js, timeout};

use crate::adapter::{DRIVER, Instance, OpenCodeFactory};
use crate::client::Client;
use crate::owner::Lease;
use crate::session::{option_of, parse_model, read_catalog_model};
use crate::{catalog, prompt, server, v2, version};

/// `GENERATION_TIMEOUT`
const LIMIT: Duration = Duration::from_secs(180);
const ABORT_LIMIT: Duration = Duration::from_secs(10);
const DELETE_LIMIT: Duration = Duration::from_secs(5);

#[async_trait]
impl TextGenerator for OpenCodeFactory {
    fn writes(&self, driver: &str) -> bool {
        driver == DRIVER
    }

    async fn ask(&self, question: &TextQuestion) -> Result<Value, String> {
        self.answer(question, Tools::MayRead).await
    }

    async fn ask_without_tools(&self, question: &TextQuestion) -> Result<Value, String> {
        self.answer(question, Tools::None).await
    }
}

/// What the model of a question is offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tools {
    /// Reading, or with OpenCode 2 everything, which is then refused: OpenCode
    /// Zen refuses free models a request without tools.
    MayRead,
    /// SECURITY: nothing. OpenCode takes a tool out of its request that is
    /// denied for everything; both versions were measured
    /// (`docs/design/as-built/talia-report-sender.md`).
    None,
}

impl OpenCodeFactory {
    async fn answer(&self, question: &TextQuestion, tools: Tools) -> Result<Value, String> {
        let id = &question.selection.instance_id;
        let instance = self.writing_instance(id, &question.instance);
        let instance = instance.map_err(|error| error.to_string())?;
        // OpenCode 2 speaks another protocol and keeps its own limit.
        let text = if v2::text::speaks_it(&instance).await {
            v2::text::write(&instance, question, tools).await?
        } else {
            let written = write(&instance, question, tools);
            let written = timeout(&*instance.host.env.clock, LIMIT, written).await;
            written
                .unwrap_or_else(|| Err("OpenCode did not finish generating in time.".to_owned()))?
        };
        serde_json::from_str(json_object(&text))
            .map_err(|_| "OpenCode returned invalid structured output.".to_owned())
    }
}

/// Upstream's name for what is written. The question does not say, but its
/// schema does.
pub(crate) fn operation(schema: &str) -> &'static str {
    let has = |key: &str| schema.contains(&format!("\"{key}\":"));
    if has("needsRefinement") {
        "generateThreadTitle"
    } else if has("subject") {
        "generateCommitMessage"
    } else if has("branch") {
        "generateBranchName"
    } else if has("transcription") {
        "generateTranscriptionPostProcessing"
    } else if has("title") {
        "generatePrContent"
    } else {
        "generateReviewGuide"
    }
}

/// The session of one question. It is stopped and removed also when the
/// question is dropped.
struct Scratch {
    client: Client,
    id: String,
    clock: Arc<dyn Clock>,
    /// The model may still be at work.
    working: bool,
    removed: bool,
    /// Keeps the shared server running until the session is gone.
    lease: Option<Lease>,
}

async fn remove(client: Client, id: String, clock: Arc<dyn Clock>, working: bool) {
    if working {
        // Closing the request does not stop the work of a server that stays.
        let path = format!("/session/{id}/abort");
        let stopped = timeout(&*clock, ABORT_LIMIT, client.post(&path, None)).await;
        if !matches!(stopped, Some(Ok(_))) {
            tracing::warn!("Failed to stop cancelled OpenCode text generation.");
        }
    }
    let path = format!("/session/{id}");
    let removed = timeout(&*clock, DELETE_LIMIT, client.delete(&path)).await;
    if !matches!(removed, Some(Ok(_))) {
        tracing::warn!("Failed to remove the session of an OpenCode text generation.");
    }
}

impl Scratch {
    async fn close(mut self) {
        let clock = Arc::clone(&self.clock);
        remove(self.client.clone(), self.id.clone(), clock, self.working).await;
        self.removed = true;
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if self.removed {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let (client, id) = (self.client.clone(), self.id.clone());
        let (clock, working) = (Arc::clone(&self.clock), self.working);
        let lease = self.lease.take();
        runtime.spawn(async move {
            remove(client, id, clock, working).await;
            drop(lease);
        });
    }
}

/// The configured server or the shared one, with its version.
async fn reach(
    instance: &Instance,
    folder: &str,
) -> Result<(Client, String, Option<Lease>), String> {
    if instance.external() {
        let client = instance.external_client(folder);
        let clock = &*instance.host.env.clock;
        let version = server::verify(&client, &instance.env, clock).await?;
        return Ok((client, version, None));
    }
    let lease = instance.owner.borrow(folder).await?;
    let running = &lease.server;
    let client = Client::new(
        instance.http.clone(),
        &running.serving.url,
        &running.password,
        folder,
    );
    let version = running.version.clone();
    Ok((client, version, Some(lease)))
}

/// The images of a question as parts.
async fn images(instance: &Instance, attachments: &[Value]) -> Vec<Value> {
    let images: Vec<ChatAttachment> = attachments
        .iter()
        .filter(|it| it["type"] == "image")
        .filter_map(|it| serde_json::from_value(it.clone()).ok())
        .collect();
    let dir = instance.host.attachments_dir.clone();
    let read = tokio::task::spawn_blocking(move || prompt::file_parts(&images, &dir));
    read.await.unwrap_or_default()
}

/// The text the model answered with.
async fn write(
    instance: &Instance,
    question: &TextQuestion,
    tools: Tools,
) -> Result<String, String> {
    let selection = &question.selection;
    let Some((provider, name)) = parse_model(selection.model.as_str()) else {
        return Err("OpenCode model selection must use the 'provider/model' format.".to_owned());
    };
    let files = images(instance, &question.attachments).await;
    let (client, version, lease) = reach(instance, &question.cwd).await?;
    if let Some(broken) = version::unusable(&version) {
        return Err(broken);
    }
    let mut permission = vec![json!({"permission": "*", "pattern": "*", "action": "deny"})];
    if tools == Tools::MayRead {
        permission.push(json!({"permission": "read", "pattern": "*", "action": "allow"}));
    }
    let session = json!({
        "title": format!("T3 Code {}", operation(question.schema)),
        "permission": permission,
    });
    let created = client.post("/session", Some(&session)).await;
    let created = created.map_err(|_| "OpenCode session.create request failed.".to_owned())?;
    let id = created["id"]
        .as_str()
        .ok_or("OpenCode session.create returned no session payload.")?;
    let mut scratch = Scratch {
        client: client.clone(),
        id: id.to_owned(),
        clock: Arc::clone(&instance.host.env.clock),
        working: false,
        removed: false,
        lease,
    };

    let mut body = json!({ "model": {"providerID": provider, "modelID": name} });
    if let Some(agent) = option_of(selection, "agent") {
        body["agent"] = json!(agent);
    }
    let variant = option_of(selection, "variant").filter(|it| it != catalog::DEFAULT_VARIANT);
    if let Some(variant) = variant {
        // Only a catalog that does not list it drops a variant.
        let clock = &*instance.host.env.clock;
        let entry = read_catalog_model(&client, clock, provider, name).await;
        if entry
            .flatten()
            .is_none_or(|it| it.variants.contains(&variant))
        {
            body["variant"] = json!(variant);
        }
    }
    let asked = json!({"type": "text", "text": question.prompt});
    body["parts"] = Value::Array(std::iter::once(asked).chain(files).collect());

    scratch.working = true;
    let path = format!("/session/{}/message", scratch.id);
    let answered = client.post(&path, Some(&body)).await;
    scratch.working = false;
    let answered = answered.map_err(|_| "OpenCode session.prompt request failed.".to_owned());
    let written = answered.and_then(|answer| reply(&answer));
    scratch.close().await;
    written
}

/// The text of an answered prompt, or why there is none.
fn reply(answer: &Value) -> Result<String, String> {
    if let Some(failure) = failure(&answer["info"]["error"]) {
        return Err(failure);
    }
    let parts = answer["parts"].as_array();
    let texts = parts.into_iter().flatten();
    let texts = texts.filter(|part| part["type"] == "text");
    let text: String = texts.filter_map(|part| part["text"].as_str()).collect();
    let text = js::trim(&text);
    if text.is_empty() {
        return Err("OpenCode returned empty output.".to_owned());
    }
    Ok(text.to_owned())
}

/// What a failed prompt is told as (`openCodePromptResponseErrorDetail`).
fn failure(error: &Value) -> Option<String> {
    let said = |value: &Value| value.as_str().is_some_and(|it| !js::trim(it).is_empty());
    let name = said(&error["name"]).then(|| js::trim(error["name"].as_str().unwrap_or_default()));
    let status = error["data"]["statusCode"].as_i64();
    if name.is_none() && status.is_none() && !said(&error["data"]["message"]) {
        return None;
    }
    let detail = match (name, status) {
        (Some("ProviderAuthError"), _) | (_, Some(401 | 403)) => {
            "The model provider rejected the credentials. Check the provider's sign-in or API key in OpenCode."
        }
        (_, Some(429)) => "The model provider's usage or rate limit was reached. Try again later.",
        (Some("ContextOverflowError"), _) => {
            "The prompt is too long for the selected model's context window."
        }
        (Some("MessageAbortedError"), _) => "OpenCode stopped the generation.",
        (_, Some(status)) => {
            return Some(format!(
                "The model provider failed the request (HTTP {status})."
            ));
        }
        _ => "OpenCode could not generate the text.",
    };
    Some(detail.to_owned())
}

/// The first balanced `{…}` of a reply that reads as an object with members, or
/// else the reply itself (`extractJsonObject`).
fn json_object(text: &str) -> &str {
    let mut empty = None;
    for (start, _) in text.match_indices('{') {
        let Some(candidate) = balanced(&text[start..]) else {
            continue;
        };
        match serde_json::from_str::<Value>(candidate) {
            Ok(Value::Object(members)) if !members.is_empty() => return candidate,
            Ok(Value::Object(_)) => empty = empty.or(Some(candidate)),
            _ => {}
        }
    }
    empty.unwrap_or(text)
}

/// The text up to the brace that closes the one it starts with.
fn balanced(text: &str) -> Option<&str> {
    let (mut depth, mut quoted, mut escaped) = (0_u32, false, false);
    for (at, character) in text.char_indices() {
        match character {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '{' if !quoted => depth += 1,
            '}' if !quoted => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(&text[..=at]);
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_prompt_is_told_by_what_the_provider_said() {
        let failed = |error: Value| reply(&json!({"info": {"error": error}, "parts": []}));
        let auth = failed(json!({"name": "ProviderAuthError", "data": {}}));
        assert!(auth.unwrap_err().starts_with("The model provider rejected"));
        let other = failed(json!({"data": {"statusCode": 500}}));
        assert_eq!(
            other.unwrap_err(),
            "The model provider failed the request (HTTP 500)."
        );
        assert_eq!(
            failed(json!({})).unwrap_err(),
            "OpenCode returned empty output."
        );
        let parts = json!([{"type": "reasoning", "text": "x"}, {"type": "text", "text": " a "}]);
        assert_eq!(reply(&json!({"parts": parts})), Ok("a".to_owned()));
    }

    #[test]
    fn the_object_of_a_reply_is_found_among_prose() {
        let said = "Use the \"{\" sign, then {} or:\n```json\n{\"title\": \"a } b\"}\n```";
        assert_eq!(json_object(said), "{\"title\": \"a } b\"}");
        assert_eq!(json_object("no object"), "no object");
    }
}
