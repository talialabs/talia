//! Titles, branch names and commit messages written by a `muse serve` of its
//! own, which may only read, in an empty folder (`textGeneration.ts`).

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use talia_json::first_object;
use talia_kernel::{TextGenerator, TextQuestion};
use talia_prims::timeout;
use tokio::sync::mpsc;

use crate::adapter::{DRIVER, Instance, MuseFactory};
use crate::catalog;
use crate::msp::{Command, Connection, Incoming, MspError, REQUEST_TIMEOUT, RETRIES};
use crate::serve::Serve;
use crate::session::is_usage_limit;

/// For the whole of it.
const LIMIT: Duration = Duration::from_secs(180);
const STARTUP: Duration = Duration::from_secs(20);
const DEFAULT_EFFORT: &str = "low";

const USAGE_LIMIT: &str = "Muse Code usage limit reached. Try again after it resets.";
const SIGNED_OUT: &str = "Muse Code is not signed in. Run `muse login` on this T3 server host.";
const MODEL_FAILED: &str =
    "Muse Code's model request failed. Try again or choose another Muse model.";
const FAILED: &str =
    "Muse Code text generation failed. Check Muse login and availability on this T3 server host.";
const BAD_OUTPUT: &str = "Muse returned invalid structured output.";

#[derive(Debug, Default, Deserialize)]
struct TurnError {
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    quota: Option<Value>,
}

impl TurnError {
    /// `museFailureDetail`. `quota` comes only with an exhausted quota, which
    /// Muse still calls a `modelError`.
    fn detail(&self) -> &'static str {
        if self.quota.is_some() || is_usage_limit(self.message.as_deref()) {
            return USAGE_LIMIT;
        }
        match self.kind.as_deref() {
            Some("authRequired") => SIGNED_OUT,
            Some("modelError") => MODEL_FAILED,
            _ => FAILED,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Message {
    item_id: String,
    kind: String,
    revision: i64,
    #[serde(default)]
    turn_id: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    retracted: bool,
    #[serde(default)]
    truncated: bool,
}

/// What the turn that answers has said.
struct Turn {
    session: String,
    turn: String,
    /// By item, in the order they first came.
    messages: Vec<Message>,
}

impl Turn {
    /// The answer once the turn has ended. A request that needs a person ends
    /// it, after Muse is told no.
    async fn hear(
        &mut self,
        connection: &Connection,
        method: &str,
        params: &Value,
    ) -> Option<Result<String, &'static str>> {
        let ours = params["sessionId"] == self.session.as_str();
        match method {
            "item/completed" | "item/updated" => {
                let Ok(item) = Message::deserialize(&params["item"]) else {
                    return Some(Err(FAILED));
                };
                if ours && item.turn_id.as_ref() == Some(&self.turn) && item.kind == "agentMessage"
                {
                    let said = self
                        .messages
                        .iter_mut()
                        .find(|said| said.item_id == item.item_id);
                    match said {
                        Some(said) if item.revision > said.revision => *said = item,
                        Some(_) => {}
                        None => self.messages.push(item),
                    }
                }
                None
            }
            "turn/completed" if ours && params["turnId"] == self.turn.as_str() => {
                if params["terminal"] == "completed" {
                    // Commentary may come before the answer.
                    let answer = self.messages.iter().rev().find(|said| !said.retracted);
                    return Some(match answer {
                        Some(said) if said.truncated => Err(FAILED),
                        said => Ok(said.and_then(|said| said.text.clone()).unwrap_or_default()),
                    });
                }
                let error =
                    TurnError::deserialize(&params["error"]).unwrap_or_else(|_| TurnError {
                        message: params["reason"].as_str().map(str::to_owned),
                        ..TurnError::default()
                    });
                Some(Err(error.detail()))
            }
            "approval/requested" if ours => {
                let denial = params["availableChoices"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|choice| choice["decision"] == "denied");
                if let Some(denial) = denial {
                    let mut answer = Map::new();
                    answer.insert("sessionId".to_owned(), self.session.clone().into());
                    answer.insert("approvalId".to_owned(), params["approvalId"].clone());
                    answer.insert(
                        "requirementId".to_owned(),
                        params["currentRequirementId"].clone(),
                    );
                    answer.insert("choiceId".to_owned(), denial["choiceId"].clone());
                    send(connection, "approval/decide", answer).await;
                }
                Some(Err(FAILED))
            }
            "userInput/requested" if ours => {
                let mut answer = Map::new();
                answer.insert("sessionId".to_owned(), self.session.clone().into());
                answer.insert("userInputId".to_owned(), params["userInputId"].clone());
                answer.insert(
                    "reason".to_owned(),
                    "T3 Code text generation cannot request user input.".into(),
                );
                send(connection, "userInput/cancel", answer).await;
                Some(Err(FAILED))
            }
            "view/gap" => Some(Err(FAILED)),
            _ => None,
        }
    }
}

/// A refusal of something no answer is waited for.
async fn send(connection: &Connection, method: &str, params: Map<String, Value>) {
    let sent = connection
        .command(method, params, None, RETRIES, REQUEST_TIMEOUT)
        .await;
    if let Err(error) = sent {
        tracing::debug!(%error, method, "Muse did not take an answer");
    }
}

async fn ask_on(
    connection: &Connection,
    events: &mut mpsc::UnboundedReceiver<Incoming>,
    workspace: &str,
    model: Option<String>,
    effort: Option<String>,
    prompt: String,
) -> Result<String, &'static str> {
    let failed = |error: MspError| {
        tracing::warn!(%error, "Muse could not write a text");
        FAILED
    };
    let how = Serve {
        read_only: true,
        session_logging: true,
        ..Serve::default()
    };
    connection
        .initialize(how.initialize_params(), STARTUP)
        .await
        .map_err(failed)?;
    let mut start = Map::new();
    start.insert("workspaceRoot".to_owned(), workspace.into());
    start.insert("providerId".to_owned(), "meta".into());
    if let Some(model) = model {
        start.insert("modelId".to_owned(), model.into());
    }
    start.insert("approvalMode".to_owned(), "denyUnmatched".into());
    let started = connection
        .command("session/start", start, None, RETRIES, REQUEST_TIMEOUT)
        .await
        .map_err(failed)?;
    let Some(session) = started["session"]["sessionId"].as_str() else {
        return Err(FAILED);
    };
    let mut turn = Turn {
        session: session.to_owned(),
        turn: connection.mint_command_id(),
        messages: Vec::new(),
    };
    let mut params = Map::new();
    params.insert("sessionId".to_owned(), turn.session.clone().into());
    params.insert(
        "input".to_owned(),
        json!([{ "type": "text", "text": prompt }]),
    );
    if let Some(effort) = effort {
        params.insert("reasoningEffort".to_owned(), effort.into());
    }
    let acknowledged = connection.command(
        "turn/start",
        params,
        Some(turn.turn.clone()),
        RETRIES,
        REQUEST_TIMEOUT,
    );
    tokio::pin!(acknowledged);
    let mut taken = false;
    loop {
        // The turn may end before Muse has said that it takes it.
        let event = tokio::select! {
            answer = &mut acknowledged, if !taken => {
                answer.map_err(failed)?;
                taken = true;
                continue;
            }
            event = events.recv() => event,
        };
        let (method, params) = match event {
            Some(Incoming::Notification { method, params }) => (method, params),
            Some(Incoming::Failed(error)) => {
                tracing::warn!(error, "Muse ended while writing a text");
                return Err(FAILED);
            }
            None => return Err(FAILED),
        };
        if let Some(answer) = turn.hear(connection, &method, &params).await {
            return answer;
        }
    }
}

impl Instance {
    async fn write(&self, question: &TextQuestion) -> Result<Value, String> {
        let selected = talia_prims::js::trim(question.selection.model.as_str());
        let models = self.models();
        let default = selected.is_empty() || selected == catalog::DEFAULT_MODEL;
        let listed = models.iter().find(|model| {
            if default {
                model["isDefault"] == true && model["isCustom"] != true
            } else {
                model["slug"] == selected
            }
        });
        let model = if default {
            listed
                .and_then(|model| model["slug"].as_str())
                .map(str::to_owned)
        } else {
            Some(selected.to_owned())
        };
        let capabilities = listed.map_or_else(catalog::fallback_capabilities, |model| {
            model["capabilities"].clone()
        });
        let asked = question
            .selection
            .options
            .iter()
            .flat_map(|it| it.iter())
            .find(|it| it.id.as_str() == "reasoningEffort")
            .and_then(|it| json!(it.value).as_str().map(str::to_owned));
        let effort = catalog::resolve_effort(
            &capabilities,
            Some(asked.as_deref().unwrap_or(DEFAULT_EFFORT)),
        );
        let prompt = format!(
            "{}\n\nReturn only a JSON object matching this schema, with no markdown fences. Do not use tools or ask questions.\n{}",
            question.prompt, question.schema
        );

        // The request carries its context: it needs no checkout.
        let folder = tempfile::Builder::new()
            .prefix("t3code-muse-text-")
            .tempdir()
            .map_err(|error| {
                tracing::warn!(%error, "no folder for a Muse to write in");
                FAILED.to_owned()
            })?;
        let how = Serve {
            read_only: true,
            session_logging: true,
            ..Serve::default()
        };
        let args = how.args();
        let (inbox, mut events) = mpsc::unbounded_channel();
        let connection = Connection::spawn(
            &Command {
                program: &self.settings.binary_path,
                args: &args,
                env: &self.env,
                cwd: Some(folder.path()),
            },
            Arc::clone(&self.host.env.clock),
            Arc::clone(&self.host.env.uuids),
            move |event| {
                let _ = inbox.send(event);
            },
        )
        .map_err(|error| {
            tracing::warn!(%error, "Muse could not be started to write a text");
            FAILED.to_owned()
        })?;
        let answer = ask_on(
            &connection,
            &mut events,
            &folder.path().display().to_string(),
            model,
            effort,
            prompt,
        )
        .await;
        connection.close().await;
        serde_json::from_str::<Value>(first_object(talia_prims::js::trim(&answer?)))
            .ok()
            .filter(Value::is_object)
            .ok_or_else(|| BAD_OUTPUT.to_owned())
    }
}

#[async_trait]
impl TextGenerator for MuseFactory {
    fn writes(&self, driver: &str) -> bool {
        driver == DRIVER
    }

    async fn ask(&self, question: &TextQuestion) -> Result<Value, String> {
        let instance = self
            .instance(&question.selection.instance_id, &question.instance)
            .map_err(|error| error.to_string())?;
        if !instance.settings.enabled {
            return Err("Muse Code is disabled.".to_owned());
        }
        // Dropping the write stops its Muse.
        let written = instance.write(question);
        timeout(&*instance.host.env.clock, LIMIT, written)
            .await
            .unwrap_or_else(|| Err("Muse request timed out.".to_owned()))
    }
}
