//! Short texts (titles, branch names, commit messages) written by Antigravity
//! (`AntigravityTextGeneration.ts`): a session of its own in an empty folder,
//! which may do nothing and is removed once it has answered.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use talia_acp::error::{AcpError, INVALID_PARAMS, METHOD_NOT_FOUND};
use talia_acp::js::Object;
use talia_acp::runtime::{Launch, Listener, Runtime, choices, offers};
use talia_acp::wire::Later;
use talia_claude_cli::Spawner;
use talia_kernel::TextQuestion;
use talia_model::ModelSelection;
use talia_prims::js::{trim, utf16_len};
use talia_prims::{Clock, clock};
use tokio::sync::Notify;

use crate::catalog::{Catalog, DEFAULT_MODEL, thinking};
use crate::flavor::{client_capabilities, client_info, family, sign_in_method};
use crate::launch::Instance;
use crate::links::SIGN_IN;
use crate::session_files;

const TIMEOUT: Duration = Duration::from_secs(180);
const CANCEL: Duration = Duration::from_secs(2);
const MAX_OUTPUT: usize = 128_000;
const MAX_CONFIGURATION: u64 = 64_000;
const FAILED: &str = "Antigravity text generation failed.";
const UNAVAILABLE: &str = "Antigravity text generation is unavailable for profiles with global hooks or MCP configuration. Select another system model.";

/// What writes the texts of one instance.
pub struct Writing {
    pub instance: Arc<Instance>,
    pub catalog: Arc<Catalog>,
    pub spawner: Arc<dyn Spawner>,
    pub clock: Arc<dyn Clock>,
}

/// Hooks and MCP servers of the profile would run beside the question
/// (`isAntigravityTextGenerationAvailable`).
pub fn available(profile: &Path) -> bool {
    [("hooks.json", "hooks"), ("mcp_config.json", "mcpServers")]
        .iter()
        .all(|(name, key)| {
            let file = profile.join("config").join(name);
            if !file.exists() {
                return true;
            }
            let fits = fs::metadata(&file)
                .is_ok_and(|info| info.is_file() && info.len() <= MAX_CONFIGURATION);
            let Some(text) = fits.then(|| fs::read(&file).ok()).flatten() else {
                return false;
            };
            let text = String::from_utf8_lossy(&text);
            // CLI 1.5.8 writes an empty file before there is any server.
            if trim(&text).is_empty() {
                return true;
            }
            let Ok(Value::Object(all)) = talia_json::parse(&text) else {
                return false;
            };
            match all.get(*key) {
                None | Some(Value::Null) => all.is_empty(),
                Some(Value::Object(part)) => part.is_empty(),
                Some(_) => false,
            }
        })
}

/// Whether the folder has nothing but the skill folders `agy` makes itself.
fn only_runtime_folders(root: &Path) -> bool {
    let Ok(root) = fs::canonicalize(root) else {
        return false;
    };
    let allowed: Vec<PathBuf> = [".agents", ".agents/skills", ".gemini", ".gemini/skills"]
        .iter()
        .map(|name| root.join(name))
        .collect();
    let mut folders = vec![root];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = fs::read_dir(folder) else {
            return false;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                return false;
            };
            let path = entry.path();
            let real = entry.file_type().is_ok_and(|kind| kind.is_dir());
            if !real || !allowed.contains(&path) {
                return false;
            }
            folders.push(path);
        }
    }
    true
}

/// The folder of one question. What `agy` keeps of the session goes with it,
/// also when the question is given up, once `agy` has ended and writes no more.
struct Scratch {
    folder: Option<tempfile::TempDir>,
    profile: PathBuf,
    session: Option<String>,
    /// The `agy` that answers, while it may run.
    runtime: Option<Arc<Runtime>>,
}

impl Scratch {
    fn remove(&mut self) {
        let folder = self.folder.take();
        if let (Some(folder), Some(session)) = (&folder, self.session.take()) {
            session_files::remove(&self.profile, &session, folder.path());
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // Given up: the files are removed once `agy` has ended.
        let Some(runtime) = self.runtime.take() else {
            return self.remove();
        };
        runtime.kill();
        let mut left = Scratch {
            folder: self.folder.take(),
            profile: std::mem::take(&mut self.profile),
            session: self.session.take(),
            runtime: None,
        };
        tokio::spawn(async move {
            runtime.gone().await;
            left.remove();
        });
    }
}

/// What the agent said, and why its answer is not taken.
#[derive(Default)]
struct Heard {
    said: Mutex<(String, Option<&'static str>)>,
    refused: Notify,
}

impl Heard {
    fn lock(&self) -> std::sync::MutexGuard<'_, (String, Option<&'static str>)> {
        self.said.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn refuse(&self, why: &'static str) {
        self.lock().1.get_or_insert(why);
        self.refused.notify_one();
    }
}

impl Listener for Heard {
    fn sign_in_method(&self, configured: &str, initialized: &Value) -> String {
        sign_in_method(configured, initialized)
    }

    fn update(&self, runtime: &Arc<Runtime>, params: Object) -> Option<Later> {
        let update = params.get("update")?;
        let kind = update["sessionUpdate"].as_str();
        if matches!(kind, Some("tool_call" | "tool_call_update")) {
            self.refuse("Antigravity attempted tool work during text generation.");
            return None;
        }
        let own = params.get("sessionId").and_then(Value::as_str) == runtime.session().as_deref();
        let content = &update["content"];
        if !own || kind != Some("agent_message_chunk") || content["type"] != "text" {
            return None;
        }
        let text = content["text"].as_str()?;
        let mut said = self.lock();
        if utf16_len(&said.0) + utf16_len(text) > MAX_OUTPUT {
            drop(said);
            self.refuse("Antigravity text generation exceeded the output limit.");
            return None;
        }
        said.0.push_str(text);
        None
    }

    fn request(&self, runtime: &Arc<Runtime>, id: Value, method: &str, _params: Object) {
        let answer = match method {
            "session/request_permission" => {
                self.refuse(
                    "Antigravity text generation requested a tool permission or user input.",
                );
                Ok(json!({"outcome": {"outcome": "cancelled"}}))
            }
            "elicitation/create" => {
                self.refuse("Antigravity text generation requested user input.");
                Ok(json!({"action": "decline"}))
            }
            _ => {
                self.refuse("Antigravity text generation requested a tool or user input.");
                let text = "Tools and user input are disabled for text generation.";
                Err(AcpError::request(METHOD_NOT_FOUND, text))
            }
        };
        runtime.respond(id, answer);
    }

    fn closed(&self, _runtime: &Arc<Runtime>, _error: &AcpError) {}
}

fn told(error: &AcpError) -> String {
    tracing::warn!(%error, "Antigravity could not write a text");
    if crate::flavor::needs_sign_in(error) {
        SIGN_IN.to_owned()
    } else {
        FAILED.to_owned()
    }
}

impl Writing {
    /// The object Antigravity answers the question with, or why it has none.
    pub async fn write(&self, question: &TextQuestion) -> Result<Value, String> {
        let asked = self.asked(question);
        let asked = clock::timeout(&*self.clock, TIMEOUT, self.catalog.beside(asked)).await;
        match asked {
            None => Err("Antigravity text generation timed out.".to_owned()),
            // A sign-in or sign-out ends it.
            Some(None) => Err(FAILED.to_owned()),
            Some(Some(answer)) => answer,
        }
    }

    async fn asked(&self, question: &TextQuestion) -> Result<Value, String> {
        let instance = Arc::clone(&self.instance);
        let failed = |error: &dyn std::fmt::Display| {
            tracing::warn!(%error, "Antigravity could not write a text");
            FAILED.to_owned()
        };
        instance.probe_path(false).await;
        let prepare = {
            let instance = Arc::clone(&instance);
            move || {
                if !available(&instance.profile) {
                    return Err(UNAVAILABLE.to_owned());
                }
                let folder = tempfile::Builder::new()
                    .prefix("t3-antigravity-text-")
                    .tempdir()
                    .map_err(|error| error.to_string())?;
                let command = instance.command(folder.path(), &[], None)?;
                Ok((folder, command))
            }
        };
        let (folder, (command, _lease)) = tokio::task::spawn_blocking(prepare)
            .await
            .map_err(|error| failed(&error))??;
        let working = folder.path().to_path_buf();
        let mut scratch = Scratch {
            folder: Some(folder),
            profile: instance.profile.clone(),
            session: None,
            runtime: None,
        };
        let cwd = working.display().to_string();
        let launch = Launch {
            command,
            client_info: client_info(),
            client_capabilities: client_capabilities(false),
            auth_method: Some(instance.auth_method.clone()),
            authenticate_eagerly: true,
            prefer_resume: true,
            cwd,
            mcp_servers: Vec::new(),
            additional_directories: Vec::new(),
        };
        let heard = Arc::new(Heard::default());
        let listener = Arc::clone(&heard) as Arc<dyn Listener>;
        let runtime = Runtime::start(&*self.spawner, launch, Arc::clone(&self.clock), listener)
            .await
            .map_err(|error| told(&error))?;
        scratch.runtime = Some(Arc::clone(&runtime));
        let written = async {
            let session = runtime
                .open(None, None)
                .await
                .map_err(|error| told(&error))?;
            if !is_session_id(&session) {
                return Err("Antigravity returned an invalid text helper session ID.".to_owned());
            }
            scratch.session = Some(session);
            runtime
                .set_mode("default")
                .await
                .map_err(|error| told(&error))?;
            select(&runtime, &self.catalog, &question.selection)
                .await
                .map_err(|_| {
                    "Could not select the Antigravity model for text generation.".to_owned()
                })?;
            let text = [
                "Use only the input below. Do not use tools, read or write files, run commands, or ask questions.",
                "Return only the requested JSON object.",
                "",
                &question.prompt,
            ]
            .join("\n");
            let prompt = vec![json!({"type": "text", "text": text})];
            runtime.prompt(prompt).1.await.map_err(|error| told(&error))
        };
        tokio::pin!(written);
        let answered = tokio::select! {
            answered = &mut written => answered,
            () = heard.refused.notified() => {
                let cancel = clock::timeout(&*self.clock, CANCEL, runtime.cancel());
                tokio::pin!(cancel);
                // The cancellation is over when the prompt it ends is, so
                // that one is still heard.
                tokio::select! {
                    biased;
                    _ = &mut cancel => {}
                    _ = &mut written => {
                        let _ = cancel.await;
                    }
                }
                Ok(Value::Null)
            }
        };
        // What it keeps of the session is removed once it writes no more.
        runtime.kill();
        runtime.gone().await;
        scratch.runtime = None;
        let (said, refused) = std::mem::take(&mut *heard.lock());
        if let Some(refused) = refused {
            return Err(refused.to_owned());
        }
        if answered?["stopReason"] == "cancelled" {
            return Err("Antigravity text generation was cancelled.".to_owned());
        }
        if !only_runtime_folders(&working) {
            return Err("Antigravity wrote files during text generation.".to_owned());
        }
        let said = trim(&said);
        if said.is_empty() {
            return Err("Antigravity returned empty text generation output.".to_owned());
        }
        serde_json::from_str::<Value>(talia_json::first_object(said))
            .ok()
            .filter(Value::is_object)
            .ok_or_else(|| "Antigravity returned invalid structured output.".to_owned())
    }
}

/// A version 4 UUID.
fn is_session_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(at, byte)| match at {
            8 | 13 | 18 | 23 => *byte == b'-',
            14 => *byte == b'4',
            19 => matches!(byte.to_ascii_lowercase(), b'8' | b'9' | b'a' | b'b'),
            _ => byte.is_ascii_hexdigit(),
        })
}

/// The model and thinking level of the selection
/// (`applyAntigravityAcpModelSelection`).
async fn select(
    runtime: &Arc<Runtime>,
    catalog: &Catalog,
    selection: &ModelSelection,
) -> Result<(), AcpError> {
    let options = runtime.config_options();
    let option = options.iter().find(|option| option["id"] == "model");
    let current = option.and_then(|option| option["currentValue"].as_str());
    let listed = option.map(choices).unwrap_or_default();
    let listed: Vec<&str> = listed
        .iter()
        .filter_map(|it| it["value"].as_str())
        .collect();
    let asked = selection.model.as_str();
    let explicit = asked != DEFAULT_MODEL;
    let resolved = if explicit {
        Some(asked.to_owned())
    } else {
        let known = catalog.known();
        let shown = known.models.iter().find(|model| {
            let aliases = model["aliases"].as_array();
            aliases.is_some_and(|all| all.iter().any(|it| it == DEFAULT_MODEL))
        });
        let shown = shown.and_then(|model| model["slug"].as_str());
        // An older id also names a level, so the alias takes its family.
        shown
            .and_then(|shown| {
                let listed_as = listed.iter().copied().find(|it| *it == shown);
                listed_as.or_else(|| family(&listed, shown))
            })
            .or(current)
            .map(str::to_owned)
    };
    if let Some(model) = resolved
        && (explicit || Some(model.as_str()) != current)
    {
        if listed.contains(&model.as_str()) {
            runtime.set_config_option("model", &json!(model)).await?;
        } else if family(&listed, &model).is_some() {
            let params =
                json!({"sessionId": runtime.session(), "configId": "model", "value": model});
            runtime.request("session/set_config_option", params).await?;
        } else {
            let text =
                format!("Antigravity model '{model}' is unavailable for this Google account.");
            return Err(AcpError::request(INVALID_PARAMS, text));
        }
    }
    let options = runtime.config_options();
    let Some(level) = thinking(&options) else {
        return Ok(());
    };
    let Some(id) = level["id"].as_str() else {
        return Ok(());
    };
    let saved = selection.options.iter().flat_map(|options| options.iter());
    let selected = saved
        .filter_map(|option| serde_json::to_value(option).ok())
        .find(|option| option["id"] == id)
        .and_then(|option| option["value"].as_str().map(str::to_owned));
    let selected = selected.as_deref();
    if let Some(selected) = selected
        && level["currentValue"] != selected
        && offers(level, selected)
    {
        match runtime.set_config_option(id, &json!(selected)).await {
            Err(error) if error.code() != Some(INVALID_PARAMS) => return Err(error),
            _ => {}
        }
    }
    Ok(())
}
