//! The next message a thread's user may type. Pi predicts nothing itself, so a
//! copy of the session is asked (`samplePromptSuggestion`). The copy loads what
//! the live Pi does, so its request can reuse the turn's prompt cache, and a
//! guard extension blocks every tool call.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use talia_claude_events::{can_suggest_prompt, offerable};
use talia_prims::{js, timeout};
use talia_provider::{AdapterEvent, StartTurn};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

use super::{Shared, State, Turn};
use crate::launch::{self, Launch};
use crate::rpc::{Command, Connection, Events};
use crate::tool_items::content_text;

const INSTRUCTION: &str = include_str!("../../data/suggestion-instruction.txt");
const GUARD: &str = include_str!("../../data/suggestion-guard.ts");
/// Names the live session to the guard, so the copy's requests share its cache.
const CACHE_SESSION: &str = "T3_PI_CACHE_SESSION_ID";
/// `PI_PROMPT_SUGGESTION_TIMEOUT`.
const LIMIT: Duration = Duration::from_secs(120);

/// The session file as far as its last whole line, and the guard, in a folder
/// that goes with them. Pi repairs a torn last line by writing to the file.
struct Copied {
    dir: TempDir,
    snapshot: PathBuf,
    guard: PathBuf,
}

fn copy(session: &Path) -> std::io::Result<Option<Copied>> {
    let bytes = fs::read(session)?;
    let Some(end) = bytes.iter().rposition(|byte| *byte == b'\n') else {
        return Ok(None);
    };
    let dir = tempfile::Builder::new()
        .prefix("t3-pi-suggestion-")
        .tempdir()?;
    let snapshot = dir.path().join("snapshot.jsonl");
    let guard = dir.path().join("suggestion-guard.ts");
    fs::write(&snapshot, &bytes[..=end])?;
    fs::write(&guard, GUARD)?;
    Ok(Some(Copied {
        dir,
        snapshot,
        guard,
    }))
}

fn text<'a>(of: &'a Value, key: &str) -> Option<&'a str> {
    of.get(key).and_then(Value::as_str)
}

/// The text of the last message the model completed, as the copy streams it.
#[derive(Default)]
struct Reply {
    streamed: BTreeMap<u64, String>,
    text: Option<String>,
}

impl Reply {
    fn hear(&mut self, event: &Value) {
        let message = &event["message"];
        let assistant = text(message, "role") == Some("assistant");
        match text(event, "type") {
            Some("message_update") => {
                let update = &event["assistantMessageEvent"];
                let index = update["contentIndex"].as_u64().unwrap_or_default();
                let piece = |key| text(update, key).unwrap_or_default();
                match text(update, "type") {
                    Some("text_start") => {
                        self.streamed.insert(index, String::new());
                    }
                    Some("text_delta") => {
                        let said = self.streamed.entry(index).or_default();
                        said.push_str(piece("delta"));
                    }
                    Some("text_end") => {
                        let said = self.streamed.entry(index).or_default();
                        if !piece("content").is_empty() {
                            piece("content").clone_into(said);
                        }
                    }
                    _ => {}
                }
            }
            Some("message_start") if assistant => {
                self.streamed.clear();
                self.text = None;
            }
            Some("message_end") if assistant => {
                // An extension can edit the message after it was streamed.
                self.text = (text(message, "stopReason") == Some("stop")).then(|| {
                    if self.streamed.is_empty() {
                        content_text(&message["content"])
                    } else {
                        self.streamed.values().map(String::as_str).collect()
                    }
                });
                self.streamed.clear();
            }
            _ => {}
        }
    }
}

/// Reads the copy until it settles, and answers no to what it asks.
async fn reply(connection: &Connection, mut events: Events) -> Result<String, String> {
    let mut reply = Reply::default();
    while let Some(event) = events.recv().await {
        let event = event.map_err(|error| error.to_string())?;
        let dialog = matches!(
            text(&event, "method"),
            Some("select" | "confirm" | "input" | "editor")
        );
        if text(&event, "type") == Some("extension_ui_request") && dialog {
            // It would wait for a user who never sees it.
            let answer =
                json!({ "type": "extension_ui_response", "id": event["id"], "cancelled": true });
            connection
                .send(&answer)
                .map_err(|error| error.to_string())?;
            continue;
        }
        reply.hear(&event);
        if text(&event, "type") == Some("agent_settled") {
            return Ok(reply.text.unwrap_or_default());
        }
    }
    Err("the copy ended without an answer".to_owned())
}

/// What the suggestion after `turn` follows: the opening message, or the last
/// steer Pi took, which has no context of the server's before it.
fn source(turn: &Turn) -> StartTurn {
    let mut source = (*turn.input).clone();
    if let Some(steer) = &turn.last_steer {
        source.message = steer.clone();
        source.inline_context_length = None;
    }
    source
}

impl Shared {
    /// After a completed turn: asks for a suggestion, and gives up the one asked
    /// for before in the thread.
    pub(super) fn suggest(self: &Arc<Self>, state: &State, turn: &Turn) {
        let Some(session) = state.native_file().map(str::to_owned) else {
            return;
        };
        let source = source(turn);
        let wanted = turn.has_model_prompt
            && can_suggest_prompt(&source)
            && !js::trim(&source.message.text).starts_with('/');
        let cancel = self.ended.child_token();
        {
            let mut running = self.samplers.lock().unwrap_or_else(PoisonError::into_inner);
            let previous = if wanted {
                running.insert(source.thread_id.clone(), cancel.clone())
            } else {
                running.remove(&source.thread_id)
            };
            if let Some(previous) = previous {
                previous.cancel();
            }
        }
        if wanted {
            tokio::spawn(Arc::clone(self).sampled(session, source, cancel));
        }
    }

    async fn sampled(
        self: Arc<Self>,
        session: String,
        source: StartTurn,
        cancel: CancellationToken,
    ) {
        let clock = Arc::clone(&self.instance.host.env.clock);
        let sample = timeout(&*clock, LIMIT, self.sample(&session, &source));
        tokio::select! {
            () = cancel.cancelled() => {}
            done = sample => match done {
                Some(Ok(())) => {}
                // What the model said can be in an error, so it stays out.
                Some(Err(_)) | None => tracing::debug!("Pi could not suggest a message"),
            },
        }
    }

    async fn sample(&self, session: &str, source: &StartTurn) -> Result<(), String> {
        let settings = self.instance.host.settings.as_ref();
        if !settings.is_some_and(|it| it.current().prompt_suggestions_enabled) {
            return Ok(());
        }
        let failed = |error: crate::rpc::RpcError| error.to_string();
        let get = json!({ "type": "get_state" });
        let live = self.request(get).await.map_err(failed)?;
        let model = &live["model"];
        let (Some(provider), Some(model)) = (text(model, "provider"), text(model, "id")) else {
            return Ok(());
        };
        if text(&live, "sessionFile") != Some(session) {
            return Ok(());
        }
        let file = PathBuf::from(session);
        let copied = tokio::task::spawn_blocking(move || copy(&file));
        let copied = copied.await.map_err(|error| error.to_string())?;
        let Some(copied) = copied.map_err(|error| error.to_string())? else {
            return Ok(());
        };

        let launch = Launch {
            launch_args: &self.launch_args,
            short_lived: true,
            extension: Some(&self.extension),
            mcp: self.mcp.as_deref(),
            // Approvals would wait on a user no one asks; the guard blocks
            // every call instead.
            runtime_mode: Some("full-access"),
            ..Launch::default()
        };
        let mut environment = self.environment.clone();
        if let Some(id) = text(&live, "sessionId") {
            environment.insert(CACHE_SESSION.into(), id.into());
        }
        let (mut args, environment) = launch::build(&launch, &environment);
        for (flag, path) in [
            ("--extension", copied.guard.as_path()),
            ("--session-dir", copied.dir.path()),
            ("--fork", copied.snapshot.as_path()),
        ] {
            args.extend([flag.to_owned(), path.display().to_string()]);
        }
        let command = Command {
            program: &self.instance.settings.binary_path,
            args: &args,
            env: &environment,
            cwd: Some(Path::new(&self.cwd)),
            marker: self.instance.host.env.uuids.v4(),
        };
        let clock = Arc::clone(&self.instance.host.env.clock);
        // Recorded as the session's own Pi is.
        let spawning = async { Connection::spawn(&command, clock) };
        let spawned = self.native.clone().during(spawning).await;
        let (connection, events) = spawned.map_err(failed)?;
        let asking = async {
            let set = json!({ "type": "set_model", "provider": provider, "modelId": model });
            connection.request(set).await.map_err(failed)?;
            if let Some(level) = text(&live, "thinkingLevel") {
                let set = json!({ "type": "set_thinking_level", "level": level });
                connection.request(set).await.map_err(failed)?;
            }
            let prompt = json!({ "type": "prompt", "message": INSTRUCTION });
            connection.request(prompt).await.map_err(failed)?;
            Ok(())
        };
        let answered = tokio::try_join!(reply(&connection, events), asking);
        connection.terminate().await;
        let (said, ()) = answered?;
        // A decorated text of an extension is not the model's suggestion.
        let decorated = said
            .chars()
            .any(|it| it.is_control() && !matches!(it, '\t' | '\n' | '\r'));
        if let Some(suggestion) = offerable(source, &said).filter(|_| !decorated) {
            let state = self.state.lock().await;
            state.emit(AdapterEvent::PromptSuggestion {
                thread: source.thread_id.clone(),
                run: source.run_id.clone(),
                text: suggestion.to_owned(),
            });
        }
        Ok(())
    }
}
