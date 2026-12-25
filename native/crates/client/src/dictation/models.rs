//! The speech models of a server's own engine (`/api/voice/models`): what there is, and getting,
//! choosing and deleting one, as the web app's Settings → Voice.

use std::time::Duration;

use hyper::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use super::Heard;
use super::browser::{Benchmark, Tier};
use super::desk::{Missed, Wires};

/// As long as a large model may take over a slow link (`INFERENCE_OR_DOWNLOAD_TIMEOUT_MS`).
const DOWNLOAD_PATIENCE: Duration = Duration::from_secs(30 * 60);
const PATIENCE: Duration = Duration::from_secs(30);
/// How often a download is looked at.
const AGAIN: Duration = Duration::from_secs(1);
/// And how soon a list that could not be read is asked for once more.
const AFTER_FAILURE: Duration = Duration::from_secs(5);

/// A refusal that says nothing more.
const NOT_DONE: &str = "The server could not do that.";
pub const NO_ANSWER: &str = "No answer came; it may have been done.";

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Model {
    pub id: String,
    pub name: String,
    pub description: String,
    pub size: u64,
    /// `downloadable`, `downloading`, `verifying` or `installed`.
    pub state: String,
    pub downloaded: Option<u64>,
    pub active: bool,
    pub recommended: bool,
    /// The file of the person's own that is used in place of a download.
    pub linked_from: Option<String>,
    /// The codes of the languages it speaks.
    pub languages: Vec<String>,
    pub supports_language_detection: bool,
    pub supports_streaming: bool,
    pub supports_translation: bool,
    pub benchmark: Option<Benchmark>,
}

impl Model {
    #[must_use]
    pub fn is_coming(&self) -> bool {
        self.state == "downloading" || self.state == "verifying"
    }

    /// How much of it is here, in hundredths.
    #[must_use]
    pub fn percent(&self) -> u64 {
        let here = self.downloaded.unwrap_or(0).min(self.size);
        (here * 100).checked_div(self.size).unwrap_or(0)
    }
}

/// What a server says of its models.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Models {
    /// Why this server writes nothing down, if it does not.
    pub unsupported: Option<String>,
    pub models: Vec<Model>,
    /// How its engine runs them.
    pub engine: EngineStatus,
}

/// A graphics device the engine can use.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Gpu {
    pub id: String,
    pub name: String,
}

/// What the status says of the engine (`EnvironmentSpeechStatus`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EngineStatus {
    /// `missing-model` as long as the selected model is not on the server.
    pub state: String,
    /// The selected model, its name, and its size in bytes.
    pub model_id: String,
    pub model: String,
    pub size: u64,
    /// `auto`, `cpu` or `gpu:<id>`.
    pub acceleration: String,
    pub gpu_devices: Vec<Gpu>,
    /// `never`, `immediately`, `min_2`, …; empty where the server says nothing.
    pub model_unload_timeout: String,
    /// `unloaded`, `loaded` or `busy`; none where the server cannot say.
    pub model_load_state: Option<String>,
    /// The selected model writes while it is spoken to.
    pub supports_streaming: bool,
    /// A file that is on the server's disk can be used.
    pub supports_model_linking: bool,
    /// `cpu` or `accelerated`: which reference machine's speed is shown.
    pub benchmark_tier: String,
}

impl EngineStatus {
    #[must_use]
    pub fn tier(&self) -> Option<Tier> {
        match self.benchmark_tier.as_str() {
            "cpu" => Some(Tier::Cpu),
            "accelerated" => Some(Tier::Accelerated),
            _ => None,
        }
    }

    /// What an older server leaves out, as the web app's contract fills it in.
    fn filled(mut self) -> Self {
        if self.benchmark_tier.is_empty() {
            let processor = self.acceleration == "cpu"
                || (self.acceleration == "auto" && self.gpu_devices.is_empty());
            let tier = if processor { "cpu" } else { "accelerated" };
            tier.clone_into(&mut self.benchmark_tier);
        }
        self
    }
}

impl Models {
    /// Whether what was said can change with nothing asked of it: a model on its way, or a
    /// server that says whether one is in its memory (the web app's "Model memory").
    fn can_change(&self) -> bool {
        self.models.iter().any(Model::is_coming) || self.engine.model_load_state.is_some()
    }
}

/// A change to one model, or to the engine that runs them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// Fetches it and then uses it.
    Download,
    Use,
    Cancel,
    Delete,
    /// Uses the models at a path on the server's machine. The path goes where the id does.
    Link,
    /// Lets the model in memory go.
    Unload,
    /// Which hardware transcribes; the choice goes where the id does.
    Hardware,
    /// When an idle model leaves memory; the choice goes where the id does.
    UnloadTimeout,
}

/// The server's sentence for a refusal.
fn refused(answer: &Value) -> String {
    let detail = answer["detail"].as_str().filter(|one| !one.is_empty());
    match (detail, answer["reason"].as_str()) {
        (Some(detail), _) => detail.to_owned(),
        (None, Some("speech_busy")) => "The server is busy with another model.".to_owned(),
        (None, Some("speech_unavailable")) => "This server can’t transcribe audio.".to_owned(),
        _ => NOT_DONE.to_owned(),
    }
}

fn missed(missed: Missed) -> String {
    match missed {
        Missed::NotSent(why) => why,
        Missed::Lost => NO_ANSWER.to_owned(),
    }
}

fn answered(answer: Result<(bool, Value), Missed>) -> Result<Value, String> {
    let (worked, answer) = answer.map_err(missed)?;
    if worked {
        Ok(answer)
    } else {
        Err(refused(&answer))
    }
}

async fn list(wires: &Wires) -> Result<Models, String> {
    let unreadable = || "Could not load transcription models.".to_owned();
    let status = wires.get("/api/voice/status").await;
    let status = status.map_err(missed)?.ok_or_else(unreadable)?;
    if status["supported"] != true {
        let reason = status["reason"].as_str().unwrap_or_default().to_owned();
        return Ok(Models {
            unsupported: Some(reason),
            ..Models::default()
        });
    }
    let engine: EngineStatus = serde_json::from_value(status).map_err(|_| unreadable())?;
    let answer = wires.get("/api/voice/models").await;
    let answer = answer.map_err(missed)?.ok_or_else(unreadable)?;
    let models = serde_json::from_value(answer["models"].clone()).map_err(|_| unreadable())?;
    Ok(Models {
        unsupported: None,
        models,
        engine: engine.filled(),
    })
}

/// Says what there is, and again as long as that can change by itself. A failure ends nothing:
/// whoever has a list keeps it, and it is asked for again. It is ended from outside when nobody
/// looks any more.
pub(super) async fn watch(wires: Wires, number: u64) {
    loop {
        let listed = list(&wires).await;
        let wait = match &listed {
            Ok(listed) if listed.can_change() => Some(AGAIN),
            Ok(_) => None,
            Err(_) => Some(AFTER_FAILURE),
        };
        wires.tell(number, Heard::Models(listed));
        let Some(wait) = wait else {
            return;
        };
        tokio::time::sleep(wait).await;
    }
}

async fn send(wires: &Wires, path: &str, body: Value, patience: Duration) -> Result<Value, String> {
    answered(wires.post_json(Method::POST, path, &body, patience).await)
}

async fn post(wires: &Wires, path: &str, id: &str, patience: Duration) -> Result<Value, String> {
    send(wires, path, json!({ "modelId": id }), patience).await
}

async fn carry_out(wires: &Wires, change: Change, id: &str) -> Result<(), String> {
    let path = |what: &str| format!("/api/voice/models/{what}");
    match change {
        Change::Download => {
            let done = post(wires, &path("download"), id, DOWNLOAD_PATIENCE).await?;
            // As `installEnvironmentSpeechModel`: what was fetched is used, unless it was stopped.
            let installed = done["models"].as_array().is_some_and(|models| {
                models.iter().any(|one| {
                    one["id"] == id && one["state"] == "installed" && one["active"] != true
                })
            });
            if done["cancelled"] != true && installed {
                post(wires, &path("select"), id, PATIENCE).await?;
            }
        }
        Change::Use => {
            post(wires, &path("select"), id, PATIENCE).await?;
        }
        Change::Cancel => {
            post(wires, &path("cancel"), id, PATIENCE).await?;
        }
        Change::Delete => {
            post(wires, &path("remove"), id, PATIENCE).await?;
        }
        Change::Link => {
            let body = json!({ "path": id });
            // Hashing several large files takes long.
            let linked = send(wires, &path("link"), body, DOWNLOAD_PATIENCE).await;
            linked.map_err(|why| {
                if why == NOT_DONE {
                    "No speech model was found at that path.".to_owned()
                } else {
                    why
                }
            })?;
        }
        Change::Unload => {
            send(wires, &path("unload"), json!({}), PATIENCE).await?;
        }
        Change::Hardware => {
            let body = json!({ "acceleration": id });
            send(wires, "/api/voice/acceleration", body, PATIENCE).await?;
        }
        Change::UnloadTimeout => {
            let body = json!({ "timeout": id });
            send(wires, "/api/voice/model-unload-timeout", body, PATIENCE).await?;
        }
    }
    Ok(())
}

/// Carries a change out. While a model is fetched, how far it is is told as `watched`.
pub(super) async fn change(wires: Wires, number: u64, watched: u64, change: Change, id: String) {
    let done = {
        let done = carry_out(&wires, change, &id);
        tokio::pin!(done);
        let looking = async {
            loop {
                tokio::time::sleep(AGAIN).await;
                wires.tell(watched, Heard::Models(list(&wires).await));
            }
        };
        tokio::select! {
            done = &mut done => done,
            () = looking => Ok(()),
        }
    };
    wires.tell(number, Heard::Changed(done));
    wires.tell(watched, Heard::Models(list(&wires).await));
}
