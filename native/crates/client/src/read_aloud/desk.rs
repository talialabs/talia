//! What reading aloud has under way, each a task of its own beside the socket. A task ends when
//! the app drops it.

use std::collections::HashMap;
use std::time::Duration;

use hyper::body::Bytes;
use hyper::{Method, Request, header};
use serde_json::Value;
use tokio::task::JoinHandle;

use super::{Ask, Catalog, Heard, Provider, Recording, Settings, Speed};
use super::{audio_path, catalog_path, refusal, start};
use crate::client::{Event, NOT_CONNECTED};
use crate::dictation::Wires;
use crate::http;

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
                    let made = make(&wires, &settings, &text).await;
                    tell(&wires, number, Heard::Recording(made));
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
    let session = wires.keys.session().await?;
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::CONTENT_LENGTH, body.len());
    let mut request = session.sign(request);
    if !body.is_empty() {
        request = request.header(header::CONTENT_TYPE, "application/json");
    }
    let (origin, trust) = (session.origin(), session.trust());
    let sent = http::transfer(patience, origin, trust, request, body.into());
    // A connection that ends meanwhile ends the request.
    let answered = tokio::select! {
        answered = sent => answered,
        () = wires.keys.lost() => return Err(NOT_CONNECTED.to_owned()),
    };
    let (status, answer) =
        answered.map_err(|error| format!("The server was not reached: {error}"))?;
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

async fn make(wires: &Wires, settings: &Settings, text: &str) -> Result<Recording, String> {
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
    Ok(Recording {
        mp3: mp3.to_vec().into(),
        made_at: Speed::of(catalog.made_at(settings)),
    })
}
