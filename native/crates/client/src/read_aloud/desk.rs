//! What reading aloud has under way, each a task of its own beside the socket. A task ends when
//! the app drops it.

use std::collections::HashMap;
use std::time::Duration;

use hyper::body::Bytes;
use hyper::{Method, Request, header};
use serde_json::{Value, json};
use tokio::task::JoinHandle;

use super::{Ask, Catalog, Formula, Heard, Provider, Recording, Settings, Speed, Timings};
use super::{audio_path, catalog_path, refusal, start};
use crate::client::Event;
use crate::dictation::Wires;
use crate::http::HttpError;

const PATIENCE: Duration = Duration::from_secs(30);
/// A provider takes long to speak a long text.
const MAKING: Duration = Duration::from_secs(10 * 60);

#[derive(Default)]
pub(crate) struct Desk {
    tasks: HashMap<u64, JoinHandle<()>>,
}

impl Desk {
    pub(crate) fn take(&mut self, ask: Ask, wires: Wires) {
        self.tasks.retain(|_, task| !task.is_finished());
        let (number, task) = match ask {
            Ask::Cancel { number } => {
                if let Some(task) = self.tasks.remove(&number) {
                    task.abort();
                }
                return;
            }
            Ask::Catalog { number, provider } => {
                let task = tokio::spawn(async move {
                    let catalog = catalog(&wires, provider).await;
                    tell(&wires, number, Heard::Catalog(catalog));
                });
                (number, task)
            }
            Ask::Make {
                number,
                settings,
                text,
            } => {
                let task = tokio::spawn(async move {
                    let (made, token) = match make(&wires, &settings, &text).await {
                        Ok((recording, token)) => (Ok(recording), Some(token)),
                        Err(why) => (Err(why), None),
                    };
                    tell(&wires, number, Heard::Recording(made));
                    if let Some(token) = token {
                        follow(&wires, number, &token, settings.provider).await;
                    }
                });
                (number, task)
            }
            Ask::Formulas {
                number,
                provider,
                formulas,
            } => {
                let task = tokio::spawn(async move {
                    let words = say(&wires, provider, &formulas).await;
                    tell(&wires, number, Heard::Formulas(words));
                });
                (number, task)
            }
        };
        self.tasks.insert(number, task);
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        for task in self.tasks.values() {
            task.abort();
        }
    }
}

fn tell(wires: &Wires, number: u64, heard: Heard) {
    // Nobody listens when the app is closing.
    let _ = wires.events.send(Event::ReadAloud { number, heard });
    (wires.wake)();
}

/// The body of an answer that worked; otherwise why not, in the web app's words.
async fn ask(
    wires: &Wires,
    method: Method,
    path: &str,
    body: Vec<u8>,
    patience: Duration,
    provider: Provider,
) -> Result<Bytes, String> {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::CONTENT_LENGTH, body.len());
    if !body.is_empty() {
        request = request.header(header::CONTENT_TYPE, "application/json");
    }
    let answered = wires
        .keys
        .transfer(patience, request, body.into(), true)
        .await;
    let (status, answer) = answered.map_err(|error| match error {
        HttpError::NotSent(why) => why,
        error => format!("The server was not reached: {error}"),
    })?;
    if status.is_success() {
        return Ok(answer);
    }
    let answer: Value = serde_json::from_slice(&answer).unwrap_or(Value::Null);
    Err(match answer["reason"].as_str() {
        Some(reason) => refusal(provider.id(), reason),
        None => format!("The server answered {status}."),
    })
}

async fn catalog(wires: &Wires, provider: Provider) -> Result<Catalog, String> {
    let path = catalog_path(provider);
    let answer = ask(wires, Method::GET, &path, Vec::new(), PATIENCE, provider).await?;
    serde_json::from_slice(&answer).map_err(|_| "The server's voices could not be read.".to_owned())
}

/// The words the server has for formulas. Without them they are read as their TeX.
async fn say(wires: &Wires, provider: Provider, formulas: &[Formula]) -> Vec<Option<String>> {
    let body = json!({"formulas": formulas, "language": "en"});
    let body = talia_json::stringify(&body).into_bytes();
    let path = "/api/voice/synthesis/math";
    let answer = ask(wires, Method::POST, path, body, MAKING, provider).await;
    let answer: Option<Value> = answer
        .ok()
        .and_then(|answer| serde_json::from_slice(&answer).ok());
    let words = answer.and_then(|mut answer| {
        let words = answer.get_mut("words").map(Value::take);
        words.and_then(|words| serde_json::from_value(words).ok())
    });
    words.unwrap_or_default()
}

/// Tells the word timings and the loudness of a started speech until the server has them all.
/// They mark the words and move the meter; the audio plays without them, so a failure ends it.
async fn follow(wires: &Wires, number: u64, token: &str, provider: Provider) {
    let (mut words, mut levels) = (0, 0);
    loop {
        let body = json!({"token": token, "after": words, "levelsAfter": levels});
        let body = talia_json::stringify(&body).into_bytes();
        let path = "/api/voice/synthesis/timings";
        let answer = ask(wires, Method::POST, path, body, MAKING, provider).await;
        let timings: Option<Timings> = answer
            .ok()
            .and_then(|answer| serde_json::from_slice(&answer).ok());
        let Some(timings) = timings else { return };
        let done = timings.done;
        words += timings.words.len();
        levels += timings.levels.len();
        // An answer with nothing new that is not the last would be asked for without end.
        let stuck = !done && timings.words.is_empty() && timings.levels.is_empty();
        tell(wires, number, Heard::Timings(timings));
        if done || stuck {
            return;
        }
    }
}

async fn make(
    wires: &Wires,
    settings: &Settings,
    text: &str,
) -> Result<(Recording, String), String> {
    let provider = settings.provider;
    let catalog = catalog(wires, provider).await?;
    if let Some(error) = &catalog.error {
        return Err(error.clone());
    }
    let (path, body) = start(settings, &catalog, text);
    let body = talia_json::stringify(&body).into_bytes();
    let answer = ask(wires, Method::POST, &path, body, MAKING, provider).await?;
    let answer: Value = serde_json::from_slice(&answer).unwrap_or(Value::Null);
    let unreadable = || "Could not play the generated speech.".to_owned();
    let path = audio_path(&answer).ok_or_else(unreadable)?;
    let mp3 = ask(wires, Method::GET, &path, Vec::new(), MAKING, provider).await?;
    if mp3.is_empty() {
        return Err(unreadable());
    }
    let recording = Recording {
        mp3: mp3.to_vec().into(),
        made_at: Speed::of(catalog.made_at(settings)),
    };
    let token = answer["token"].as_str().unwrap_or_default().to_owned();
    Ok((recording, token))
}
