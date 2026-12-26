//! Titles, branch names and commit messages written by a `pi` of its own
//! (`textGeneration.ts`): no session file, no extensions and no tools.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_json::first_object;
use talia_kernel::{TextGenerator, TextQuestion};
use talia_prims::timeout;

use crate::adapter::{DRIVER, Instance, PiFactory};
use crate::launch::{self, Launch};
use crate::rpc::{self, Connection, RpcError};
use crate::{models, version};

/// For the whole of it.
const LIMIT: Duration = Duration::from_secs(180);
const VERSION_LIMIT: Duration = Duration::from_secs(4);
const FAILED: &str = "Pi text generation failed.";

/// What the provider answered can quote credentials: only a leading HTTP status
/// is passed on.
fn turn_error(message: Option<&str>) -> String {
    let message = message.unwrap_or_default();
    let status = message.get(..3).filter(|it| {
        it.starts_with(['4', '5'])
            && it.bytes().all(|byte| byte.is_ascii_digit())
            && !message[3..].starts_with(|next: char| next.is_ascii_alphanumeric() || next == '_')
    });
    match status {
        Some(status) => {
            format!("Pi could not generate text: the model provider returned HTTP {status}.")
        }
        None => "Pi could not generate text: the model provider reported an error.".to_owned(),
    }
}

impl Instance {
    /// Why a run with a thinking level must not be tried: a release rated
    /// broken would keep the level as the user's default.
    async fn refused_thinking(&self, cwd: &Path) -> Option<String> {
        let args = ["--version".to_owned()];
        let command = rpc::Command {
            program: &self.settings.binary_path,
            args: &args,
            env: &self.env,
            cwd: Some(cwd),
            marker: self.host.env.uuids.v4(),
        };
        let output = timeout(&*self.host.env.clock, VERSION_LIMIT, rpc::run(&command)).await;
        let found = output
            .and_then(Result::ok)
            .filter(|output| output.code == Some(0))
            .and_then(|output| version::parse(&format!("{}\n{}", output.stdout, output.stderr)));
        match found {
            Some(found) => version::refusal(&found),
            None => Some(
                "T3 Code could not determine the Pi version. Update Pi and try again.".to_owned(),
            ),
        }
    }

    async fn write(&self, question: &TextQuestion) -> Result<Value, String> {
        let selection = &question.selection;
        let thinking = selection
            .options
            .iter()
            .flat_map(|it| it.iter())
            .find(|it| it.id.as_str() == "thinking")
            .and_then(|it| json!(it.value).as_str().map(str::to_owned))
            .filter(|level| models::THINKING_LEVELS.contains(&level.as_str()));
        let cwd = Path::new(&question.cwd);
        if thinking.is_some()
            && let Some(reason) = self.refused_thinking(cwd).await
        {
            return Err(reason);
        }
        let launch_args = launch::resolve_launch_args(&self.settings.launch_args)?;
        let launch = Launch {
            launch_args: &launch_args,
            ephemeral: true,
            short_lived: true,
            disable_extensions: true,
            // A helper in the background must never change the workspace.
            disable_tools: true,
            ..Launch::default()
        };
        let (args, env) = launch::build(&launch, &self.env);
        let command = rpc::Command {
            program: &self.settings.binary_path,
            args: &args,
            env: &env,
            cwd: Some(cwd),
            marker: self.host.env.uuids.v4(),
        };
        let failed = |error: RpcError| {
            tracing::warn!(operation = error.operation(), "Pi could not write a text");
            FAILED.to_owned()
        };
        let clock = Arc::clone(&self.host.env.clock);
        let (connection, mut events) = Connection::spawn(&command, clock).map_err(failed)?;
        let model = selection.model.as_str();
        if model != models::INHERIT {
            // A slug that cannot be used must not fall back to Pi's default,
            // which would misreport the model.
            let listed = connection
                .request(json!({ "type": "get_available_models" }))
                .await
                .unwrap_or_default();
            let listed = listed["models"].as_array().map_or(&[][..], Vec::as_slice);
            let Some((provider, id)) = models::resolve_slug(model, listed) else {
                return Err(format!(
                    "Pi model '{model}' must use provider/model format."
                ));
            };
            let command = json!({ "type": "set_model", "provider": provider, "modelId": id });
            match connection.request(command).await {
                Ok(_) => {}
                Err(RpcError::Failed { operation, detail }) if operation == "set_model" => {
                    let detail = detail.unwrap_or_else(|| "unknown error".to_owned());
                    return Err(format!(
                        "Pi rejected model '{model}': {detail}. If the model comes from a Pi extension or package, text generation cannot use it because it runs Pi with --no-extensions. Pick a built-in Pi model or one defined in Pi's models.json."
                    ));
                }
                Err(error) => return Err(failed(error)),
            }
        }
        if let Some(level) = thinking {
            // A level the model does not take falls back to Pi's own.
            let command = json!({ "type": "set_thinking_level", "level": level });
            match connection.request(command).await {
                Ok(_) | Err(RpcError::Failed { .. }) => {}
                Err(error) => return Err(failed(error)),
            }
        }
        connection
            .request(json!({ "type": "prompt", "message": question.prompt }))
            .await
            .map_err(failed)?;
        // Pi can try again and still answer: the last message decides.
        let mut problem = None;
        loop {
            let event = match events.recv().await {
                Some(Ok(event)) => event,
                Some(Err(error)) => return Err(failed(error)),
                None => return Err(FAILED.to_owned()),
            };
            if event["type"] == "agent_settled" {
                break;
            }
            let message = &event["message"];
            if event["type"] == "message_end" && message["role"] == "assistant" {
                problem = (message["stopReason"] == "error")
                    .then(|| turn_error(message["errorMessage"].as_str()));
            }
        }
        if let Some(problem) = problem {
            return Err(problem);
        }
        let data = connection
            .request(json!({ "type": "get_last_assistant_text" }))
            .await
            .map_err(failed)?;
        connection.terminate().await;
        let text = talia_prims::js::trim(data["text"].as_str().unwrap_or_default());
        if text.is_empty() {
            return Err("Pi returned empty output.".to_owned());
        }
        serde_json::from_str::<Value>(first_object(text))
            .ok()
            .filter(Value::is_object)
            .ok_or_else(|| "Pi returned invalid structured output.".to_owned())
    }
}

#[async_trait]
impl TextGenerator for PiFactory {
    fn writes(&self, driver: &str) -> bool {
        driver == DRIVER
    }

    async fn ask(&self, question: &TextQuestion) -> Result<Value, String> {
        let instance = self
            .instance(&question.selection.instance_id, &question.instance)
            .map_err(|error| error.to_string())?;
        let written = instance.write(question);
        timeout(&*instance.host.env.clock, LIMIT, written)
            .await
            .unwrap_or_else(|| Err("Pi request timed out.".to_owned()))
    }

    /// It never has any here (`disable_tools`, `disable_extensions`).
    async fn ask_without_tools(&self, question: &TextQuestion) -> Result<Value, String> {
        self.ask(question).await
    }
}
