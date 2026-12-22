//! Short texts (titles, branch names, commit messages) written by an added
//! agent (`textGeneration.ts`): a hidden session of its own in an empty folder,
//! which is allowed nothing and never signs in.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use indexmap::IndexMap;
use serde_json::{Value, json};
use talia_acp::error::{AcpError, INVALID_PARAMS};
use talia_acp::js::Object;
use talia_acp::runtime::{Launch, Listener, Runtime, model_option, offers};
use talia_acp::wire::Later;
use talia_claude_cli::{Spawner, process_env};
use talia_kernel::{TextGenerator, TextQuestion};
use talia_prims::{Clock, clock};

use crate::agents::Shared;
use crate::flavor::DRIVER;
use crate::launch;
use crate::settings::Instance;

/// For the whole of it: starting the agent can take as long as the answer.
const TIMEOUT: Duration = Duration::from_secs(3 * 60);
const DELETE: Duration = Duration::from_secs(5);
const FAILED: &str = "The ACP text generation request failed.";

/// Writes with whichever agent a question names.
pub struct Writer {
    pub spawner: Arc<dyn Spawner>,
    pub clock: Arc<dyn Clock>,
    /// Where a registry agent comes from.
    pub agents: Arc<Shared>,
}

/// What the agent said, message by message: it can replace and clear one.
#[derive(Default)]
struct Messages(Mutex<IndexMap<String, String>>);

impl Listener for Messages {
    fn update(&self, _runtime: &Arc<Runtime>, params: Object) -> Option<Later> {
        let update = params.get("update")?;
        let mut messages = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let id = update["messageId"].as_str().unwrap_or_default().to_owned();
        let said = |block: &Value| {
            let text = (block["type"] == "text").then(|| block["text"].as_str());
            text.flatten().unwrap_or_default().to_owned()
        };
        match update["sessionUpdate"].as_str() {
            Some("agent_message") => {
                if let Some(content) = update.get("content") {
                    let blocks = content.as_array().into_iter().flatten();
                    messages.insert(id, blocks.map(said).collect());
                }
            }
            Some("agent_message_chunk") => {
                let text = said(&update["content"]);
                messages.entry(id).or_default().push_str(&text);
            }
            _ => {}
        }
        None
    }

    fn request(&self, runtime: &Arc<Runtime>, id: Value, method: &str, _params: Object) {
        // A hidden session must never act on anything.
        let answer = match method {
            "session/request_permission" => Ok(json!({"outcome": {"outcome": "cancelled"}})),
            "elicitation/create" => Ok(json!({"action": "decline"})),
            _ => Err(AcpError::request(
                talia_acp::error::METHOD_NOT_FOUND,
                "Method not found",
            )),
        };
        runtime.respond(id, answer);
    }

    fn closed(&self, _runtime: &Arc<Runtime>, _error: &AcpError) {}
}

#[async_trait]
impl TextGenerator for Writer {
    fn writes(&self, driver: &str) -> bool {
        driver == DRIVER
    }

    async fn ask(&self, question: &TextQuestion) -> Result<Value, String> {
        let asked = clock::timeout(&*self.clock, TIMEOUT, self.asked(question)).await;
        asked.unwrap_or_else(|| Err("The ACP agent did not answer in time.".to_owned()))
    }
}

impl Writer {
    async fn asked(&self, question: &TextQuestion) -> Result<Value, String> {
        let failed = |error: &dyn std::fmt::Display| {
            tracing::warn!(%error, "an added agent could not write a text");
            FAILED.to_owned()
        };
        let entry = question.instance.clone();
        let prepared = tokio::task::spawn_blocking(move || {
            let home = std::env::home_dir().unwrap_or_default();
            let instance =
                Instance::read(&entry, &process_env(), &home).map_err(|error| error.to_string())?;
            let folder = tempfile::Builder::new()
                .prefix("t3-acp-text-")
                .tempdir()
                .map_err(|error| error.to_string())?;
            Ok::<_, String>((Arc::new(instance), folder))
        });
        let (instance, folder) = prepared
            .await
            .map_err(|error| failed(&error))?
            .map_err(|error| failed(&error))?;
        let command = launch::start(&self.agents, &instance, folder.path(), Vec::new())
            .await
            .map_err(|error| failed(&error))?;
        let method = &instance.auth_method_id;
        let cwd = folder.path().display().to_string();
        let launch = Launch {
            command,
            client_info: json!({"name": "t3-code-session-manager", "version": "0.0.0"}),
            client_capabilities: json!({
                "auth": {"terminal": false},
                "elicitation": {"url": {}},
                "fs": {"readTextFile": false, "writeTextFile": false},
                "terminal": false,
            }),
            auth_method: (!method.is_empty()).then(|| method.clone()),
            authenticate_eagerly: false,
            prefer_resume: false,
            cwd: cwd.clone(),
            mcp_servers: Vec::new(),
            additional_directories: Vec::new(),
        };
        let messages = Arc::new(Messages::default());
        let listener = Arc::clone(&messages) as Arc<dyn Listener>;
        let runtime = Runtime::start(&*self.spawner, launch, Arc::clone(&self.clock), listener)
            .await
            .map_err(|error| failed(&error))?;
        let session = runtime
            .open_unsigned()
            .await
            .map_err(|error| failed(&error))?;
        let answered = self.prompted(&runtime, question, &instance).await;
        let capabilities = runtime.initialized()["agentCapabilities"].clone();
        if !capabilities["sessionCapabilities"]["delete"].is_null() {
            let deleted = runtime.request("session/delete", json!({"sessionId": session}));
            let _ = clock::timeout(&*self.clock, DELETE, deleted).await;
        }
        runtime.kill();
        answered.map_err(|error| failed(&error))?;
        let messages = messages.0.lock().unwrap_or_else(PoisonError::into_inner);
        let text: String = messages.values().map(String::as_str).collect();
        let text = talia_prims::js::trim(&text);
        if text.is_empty() {
            return Err("The ACP agent returned no text.".to_owned());
        }
        serde_json::from_str::<Value>(json_object(text))
            .ok()
            .filter(Value::is_object)
            .ok_or_else(|| "ACP agent returned invalid structured output.".to_owned())
    }

    async fn prompted(
        &self,
        runtime: &Arc<Runtime>,
        question: &TextQuestion,
        instance: &Instance,
    ) -> Result<(), AcpError> {
        choose_model(runtime, question.selection.model.as_str(), instance).await?;
        let prompt = vec![json!({"type": "text", "text": question.prompt})];
        runtime.prompt(prompt).1.await.map(|_| ())
    }
}

/// The model asked for, if the agent offers it or the user added it.
async fn choose_model(
    runtime: &Arc<Runtime>,
    model: &str,
    instance: &Instance,
) -> Result<(), AcpError> {
    if model.is_empty() || model == "default" {
        return Ok(());
    }
    let custom = instance.custom_models.iter().any(|entry| {
        let slug = entry.as_str().or_else(|| entry["slug"].as_str());
        slug.is_some_and(|slug| talia_prims::js::trim(slug) == model)
    });
    let options = runtime.config_options();
    if let Some(option) = model_option(&options) {
        let Some(id) = option["id"].as_str() else {
            return Ok(());
        };
        if option["currentValue"] == model {
            return Ok(());
        }
        if offers(option, model) {
            return runtime.set_config_option(id, &json!(model)).await;
        }
        if custom {
            // A model the agent does not list is asked for all the same.
            let params = json!({
                "sessionId": runtime.session(), "configId": id, "value": model,
            });
            let set = runtime.request("session/set_config_option", params).await;
            return match set {
                Err(error) if error.code() != Some(INVALID_PARAMS) => Err(error),
                _ => Ok(()),
            };
        }
        return Ok(());
    }
    let models = runtime.models().unwrap_or_default();
    let listed = models["availableModels"].as_array();
    let listed = listed.is_some_and(|all| all.iter().any(|it| it["modelId"] == model));
    if listed || custom {
        return runtime.set_model(model).await;
    }
    Ok(())
}

/// The first balanced `{…}` of a reply that reads as an object with members, or
/// else the reply itself (`extractJsonObject`).
pub fn json_object(text: &str) -> &str {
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
    use super::json_object;

    #[test]
    fn the_object_of_a_reply_is_found_among_prose() {
        let reply = "Use the \"{\" sign, then {} or:\n```json\n{\"title\": \"a } b\"}\n```";
        assert_eq!(json_object(reply), "{\"title\": \"a } b\"}");
        assert_eq!(json_object("no object"), "no object");
    }
}
