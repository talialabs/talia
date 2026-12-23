//! The speech models of a server's own engine (`/api/voice/models`): what there is, and getting,
//! choosing and deleting one, as the web app's Settings → Voice.

use std::time::Duration;

use hyper::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use super::Heard;
use super::desk::{Missed, Wires};

/// As long as a large model may take over a slow link (`INFERENCE_OR_DOWNLOAD_TIMEOUT_MS`).
const DOWNLOAD_PATIENCE: Duration = Duration::from_secs(30 * 60);
const PATIENCE: Duration = Duration::from_secs(30);
/// How often a download is looked at.
const AGAIN: Duration = Duration::from_secs(1);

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
}

/// A change to one model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// Fetches it and then uses it.
    Download,
    Use,
    Cancel,
    Delete,
}

/// The server's sentence for a refusal.
fn refused(answer: &Value) -> String {
    let detail = answer["detail"].as_str().filter(|one| !one.is_empty());
    match (detail, answer["reason"].as_str()) {
        (Some(detail), _) => detail.to_owned(),
        (None, Some("speech_busy")) => "The server is busy with another model.".to_owned(),
        (None, Some("speech_unavailable")) => "This server can’t transcribe audio.".to_owned(),
        _ => "The server could not do that.".to_owned(),
    }
}

fn missed(missed: Missed) -> String {
    match missed {
        Missed::NotSent(why) => why,
        Missed::Lost => NO_ANSWER.to_owned(),
    }
}

async fn request(
    wires: &Wires,
    method: Method,
    path: &str,
    body: Vec<u8>,
    patience: Duration,
) -> Result<Value, String> {
    let answer = wires.request(method, path, body, patience).await;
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
            models: Vec::new(),
        });
    }
    let answer = wires.get("/api/voice/models").await;
    let answer = answer.map_err(missed)?.ok_or_else(unreadable)?;
    let models = serde_json::from_value(answer["models"].clone()).map_err(|_| unreadable())?;
    Ok(Models {
        unsupported: None,
        models,
    })
}

/// Says what there is, and again as long as a model is on its way.
pub(super) async fn watch(wires: Wires, number: u64) {
    loop {
        let listed = list(&wires).await;
        let coming = matches!(&listed, Ok(listed) if listed.models.iter().any(Model::is_coming));
        wires.tell(number, Heard::Models(listed));
        if !coming {
            return;
        }
        tokio::time::sleep(AGAIN).await;
    }
}

async fn post(wires: &Wires, path: &str, id: &str, patience: Duration) -> Result<Value, String> {
    let body = talia_json::stringify(&json!({ "modelId": id })).into_bytes();
    request(wires, Method::POST, path, body, patience).await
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
