//! The recordings on their way, each a task of its own beside the socket. A task ends when the app
//! drops it, and with it whatever it was sending.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::pin::pin;
use std::sync::{Arc, Weak};
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use hyper::body::Bytes;
use hyper::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message as Frame;
use url::form_urlencoded::byte_serialize;

use super::keys;
use super::models;
use super::{
    Ask, Capabilities, Engine, Failure, Heard, OPENROUTER_MODEL, Offer, Options, Provider, Spoken,
    Way, request_body, s16le,
};
use crate::client::Event;
use crate::http::HttpError;
use crate::keys::Keys;

pub(super) const PATIENCE: Duration = Duration::from_secs(30);
/// `transcribeCloudPcm`.
const CLOUD_PATIENCE: Duration = Duration::from_secs(130);
/// A model on the server's own machine can take long.
const ENGINE_PATIENCE: Duration = Duration::from_secs(30 * 60);
/// As long as a live transcription may say nothing when something is owed.
const SILENCE: Duration = Duration::from_secs(120);
/// `SPEECH_STREAM_MAX_CHUNK_BYTES`.
const LARGEST_FRAME: usize = 64_000;
/// Frames sent and not yet answered.
const WINDOW: u32 = 2;

const NOT_PREPARED: &str = "Could not prepare voice transcription.";
const NOT_WRITTEN: &str = "Voice transcription failed. Check the destination in Settings → Voice.";
/// The server can write speech down and has no model for it: one is downloaded on the Voice
/// settings page (`models`).
const NO_MODEL: &str = "Could not start voice input. The server has no speech model yet: \
                        download one in Settings → Voice.";
const CLOSED: &str = "The voice connection closed. Please record again.";
const UNEXPECTED: &str = "Unexpected speech stream response.";

/// A request that has no answer.
pub(super) enum Missed {
    /// Nothing was sent, or the connection ended: why.
    NotSent(String),
    Lost,
}

/// Why a recording's way was not found out.
enum Unchecked {
    /// It cannot be written down: what to say.
    No(String),
    /// The server did not say.
    Away,
}

/// What a task needs of the worker.
pub(crate) struct Wires {
    pub keys: Keys,
    pub events: mpsc::UnboundedSender<Event>,
    pub wake: Arc<dyn Fn() + Send + Sync>,
}

impl Wires {
    pub(super) fn tell(&self, number: u64, heard: Heard) {
        // Nobody listens when the app is closing.
        let _ = self.events.send(Event::Voice { number, heard });
        (self.wake)();
    }

    /// See [`Keys::pinned`].
    fn pinned(&self) -> Self {
        Self {
            keys: self.keys.pinned(),
            events: self.events.clone(),
            wake: Arc::clone(&self.wake),
        }
    }

    fn fail(&self, number: u64, message: impl Into<String>, again: bool) {
        let message = message.into();
        self.tell(number, Heard::Failed(Failure { message, again }));
    }

    /// The status and the JSON of a request with the session. No redirect is followed: sound and
    /// token stay with this server. A body is sound.
    pub(super) async fn request(
        &self,
        method: Method,
        path: &str,
        body: Vec<u8>,
        patience: Duration,
    ) -> Result<(bool, Value), Missed> {
        self.send(method, path, "application/octet-stream", body, patience)
            .await
            .map(|(status, answer)| (status.is_success(), answer))
    }

    /// As [`Self::request`], with a body of JSON.
    pub(super) async fn post_json(
        &self,
        method: Method,
        path: &str,
        body: &Value,
        patience: Duration,
    ) -> Result<(bool, Value), Missed> {
        let body = talia_json::stringify(body).into_bytes();
        self.send(method, path, "application/json", body, patience)
            .await
            .map(|(status, answer)| (status.is_success(), answer))
    }

    /// The request itself, with the status, for one that tells its refusals apart.
    pub(super) async fn send(
        &self,
        method: Method,
        path: &str,
        kind: &str,
        body: Vec<u8>,
        patience: Duration,
    ) -> Result<(StatusCode, Value), Missed> {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::CONTENT_LENGTH, body.len());
        if !body.is_empty() {
            request = request.header(header::CONTENT_TYPE, kind);
        }
        // A short drop of the client's own connection does not end it: this one is checked, and a
        // long transcription runs on.
        let answered = self
            .keys
            .transfer(patience, request, Bytes::from(body), true);
        let (status, answer) = answered.await.map_err(|error| match error {
            HttpError::NotSent(why) => Missed::NotSent(why),
            _ => Missed::Lost,
        })?;
        let answer = serde_json::from_slice(&answer).unwrap_or(Value::Null);
        Ok((status, answer))
    }

    /// The answer of a `GET` that worked, or `None` for the server's "no".
    pub(super) async fn get(&self, path: &str) -> Result<Option<Value>, Missed> {
        let (worked, answer) = self
            .request(Method::GET, path, Vec::new(), PATIENCE)
            .await?;
        Ok(worked.then_some(answer))
    }
}

enum Feed {
    Audio(Arc<[f32]>),
    Finish,
    Again,
}

#[derive(Default)]
pub(crate) struct Desk {
    takes: HashMap<u64, mpsc::UnboundedSender<Feed>>,
    watch: Option<tokio::task::JoinHandle<()>>,
    /// Held by every recording whose words come while it is said.
    live: Arc<()>,
}

impl Desk {
    /// A recording is written down while it is said, over a socket that ends with the connection.
    pub(crate) fn is_live(&self) -> bool {
        Arc::strong_count(&self.live) > 1
    }

    pub(crate) fn take(&mut self, ask: Ask, wires: Wires) {
        match ask {
            Ask::Offer {
                number,
                capabilities,
            } => {
                tokio::spawn(async move {
                    let offered = offer(&wires, capabilities).await;
                    wires.tell(number, Heard::Offer(offered));
                });
            }
            Ask::Start {
                number,
                way,
                options,
                pcm16,
            } => {
                let (sender, feed) = mpsc::unbounded_channel();
                self.takes.retain(|_, take| !take.is_closed());
                self.takes.insert(number, sender);
                let take = Take {
                    number,
                    way,
                    options,
                    pcm16,
                    wires,
                };
                tokio::spawn(take.run(feed, Arc::downgrade(&self.live)));
            }
            Ask::Key {
                number,
                provider,
                key,
            } => {
                tokio::spawn(keys::set(wires, number, provider, key));
            }
            Ask::Models { number } => {
                // The newest look replaces the one before.
                if let Some(watch) = self.watch.take() {
                    watch.abort();
                }
                self.watch = Some(tokio::spawn(models::watch(wires, number)));
            }
            Ask::ModelsUnseen => {
                if let Some(watch) = self.watch.take() {
                    watch.abort();
                }
            }
            Ask::Model {
                number,
                watched,
                change,
                id,
            } => {
                // Not to be dropped with a look at the list: a download goes on.
                tokio::spawn(models::change(wires, number, watched, change, id));
            }
            Ask::Clean { number, body } => {
                // Under the recording's number: `Cancel` ends the request.
                let (sender, mut feed) = mpsc::unbounded_channel();
                self.takes.insert(number, sender);
                tokio::spawn(async move {
                    if let Some(cleaned) = unless_dropped(&mut feed, clean(&wires, &body)).await {
                        wires.tell(number, Heard::Cleaned(cleaned));
                    }
                });
            }
            Ask::Audio { number, samples } => self.feed(number, Feed::Audio(samples)),
            Ask::Finish { number } => self.feed(number, Feed::Finish),
            Ask::Again { number } => self.feed(number, Feed::Again),
            Ask::Cancel { number } => {
                self.takes.remove(&number);
            }
        }
    }

    fn feed(&self, number: u64, feed: Feed) {
        if let Some(take) = self.takes.get(&number) {
            // A task that failed for good takes nothing more.
            let _ = take.send(feed);
        }
    }
}

async fn clean(wires: &Wires, body: &Value) -> Result<String, String> {
    let answer = wires.post_json(
        Method::POST,
        "/api/voice/post-process",
        body,
        ENGINE_PATIENCE,
    );
    let (worked, answer) = answer.await.map_err(|_| String::new())?;
    match answer["text"].as_str() {
        Some(text) if worked => Ok(text.to_owned()),
        _ => Err(answer["detail"].as_str().unwrap_or_default().to_owned()),
    }
}

async fn offer(wires: &Wires, capabilities: Capabilities) -> Result<Offer, String> {
    let unreachable = || "The server's voice settings could not be read.".to_owned();
    let mut offer = Offer::default();
    if capabilities.engine {
        let status = wires.get("/api/voice/status").await;
        let status = status.ok().flatten().ok_or_else(unreachable)?;
        offer.engine = ready(&status).then(|| engine(&status));
        offer.no_model = status["supported"] == true && status["state"] == "missing-model";
        // Also before there is a model: the languages of the one that is to be fetched.
        offer.spoken = (status["supported"] == true).then(|| spoken(&status));
    }
    if capabilities.cloud {
        let keys = wires.get("/api/voice/cloud/keys").await;
        let keys = keys.ok().flatten().ok_or_else(unreachable)?;
        offer.keys = Provider::ALL
            .into_iter()
            .filter(|provider| keys[provider.id()] == true)
            .collect();
    }
    Ok(offer)
}

fn ready(status: &Value) -> bool {
    status["supported"] == true && status["state"] != "missing-model"
}

fn engine(status: &Value) -> Engine {
    Engine {
        live: status["supportsStreaming"] == true || status["supportsBufferedStreaming"] == true,
        live_pcm16: status["supportsStreamPcm16"] == true,
    }
}

fn spoken(status: &Value) -> Spoken {
    let languages = status["languages"].as_array().map(Vec::as_slice);
    Spoken {
        model: status["model"].as_str().unwrap_or_default().to_owned(),
        languages: { languages.unwrap_or_default().iter() }
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        detects: status["supportsLanguageDetection"] == true,
        translates: status["supportsTranslation"] == true,
    }
}

/// `CloudSpeechError`'s words.
fn cloud_refusal(provider: Provider, reason: &str) -> String {
    let name = provider.name();
    match reason {
        "missing-key" => format!("Add your {name} API key in Settings → Voice."),
        "key-changed" => {
            format!("The {name} key changed before your recording was sent. Try again.")
        }
        "unreadable-key" => format!(
            "Couldn’t read the {name} API key. Unlock the vault on the selected environment or update the key in Settings → Voice. No audio was sent to {name}."
        ),
        "rejected-key" => format!(
            "{name} rejected this API key. Check its permissions and billing in Settings → Voice."
        ),
        "rate-limit" => {
            format!("{name} reached a usage limit. Check the account's quota or try again later.")
        }
        "model-unavailable" => format!(
            "The chosen model isn’t available on {name}. Choose another model in Settings → Voice."
        ),
        _ => format!("{name} couldn’t transcribe this recording. Try again later."),
    }
}

/// The result of `work`, unless the app drops the recording first.
async fn unless_dropped<T>(
    feed: &mut mpsc::UnboundedReceiver<Feed>,
    work: impl Future<Output = T>,
) -> Option<T> {
    let mut work = pin!(work);
    loop {
        tokio::select! {
            done = &mut work => return Some(done),
            fed = feed.recv() => fed.map(drop)?,
        }
    }
}

/// The same while the recording still runs: what it brings meanwhile is kept.
async fn hearing<T>(
    feed: &mut mpsc::UnboundedReceiver<Feed>,
    sound: &mut Sound,
    work: impl Future<Output = T>,
) -> Option<T> {
    let mut work = pin!(work);
    loop {
        tokio::select! {
            done = &mut work => return Some(done),
            fed = feed.recv() => sound.take(fed?),
        }
    }
}

/// What the recording has brought so far.
#[derive(Default)]
struct Sound {
    samples: Vec<f32>,
    finished: bool,
}

impl Sound {
    fn take(&mut self, feed: Feed) {
        match feed {
            Feed::Audio(samples) => self.samples.extend_from_slice(&samples),
            Feed::Finish => self.finished = true,
            Feed::Again => {}
        }
    }
}

struct Take {
    number: u64,
    way: Way,
    options: Options,
    pcm16: bool,
    wires: Wires,
}

impl Take {
    async fn run(self, mut feed: mpsc::UnboundedReceiver<Feed>, live_ones: Weak<()>) {
        let mut sound = Sound::default();
        // Asked while the recording runs: whether it can be written down at all, and how.
        let checked = {
            let mut check = pin!(self.check());
            loop {
                tokio::select! {
                    checked = &mut check => break checked,
                    fed = feed.recv() => match fed {
                        Some(fed) => sound.take(fed),
                        None => return,
                    },
                }
            }
        };
        let live = match checked {
            Ok(live) => live,
            Err(Unchecked::No(message)) => return self.wires.fail(self.number, message, false),
            // The recording goes on and is kept: it can be sent once the server is back.
            Err(Unchecked::Away) => None,
        };
        // Once the recording is over there is nothing left to do while it runs.
        let rest = match live {
            Some(pcm16) if !sound.finished => {
                let _held = live_ones.upgrade();
                self.live(pcm16, sound, feed).await
            }
            _ => Some((sound, feed)),
        };
        if let Some((sound, feed)) = rest {
            self.whole(sound, feed).await;
        }
    }

    /// For a live transcription, whether its socket reads 16-bit samples.
    async fn check(&self) -> Result<Option<bool>, Unchecked> {
        let not_prepared = || Unchecked::No(NOT_PREPARED.to_owned());
        match self.way {
            Way::Cloud(provider) => {
                let keys = self.wires.get("/api/voice/cloud/keys").await;
                let keys = keys.map_err(|_| Unchecked::Away)?;
                let keys = keys.ok_or_else(not_prepared)?;
                if keys[provider.id()] != true {
                    return Err(Unchecked::No(cloud_refusal(provider, "missing-key")));
                }
                Ok(None)
            }
            Way::Server => {
                let status = self.wires.get("/api/voice/status").await;
                let status = status.map_err(|_| Unchecked::Away)?;
                let status = status.ok_or_else(not_prepared)?;
                if status["supported"] != true {
                    let reason = status["reason"].as_str().map(str::to_owned);
                    return Err(reason.map_or_else(not_prepared, Unchecked::No));
                }
                if !ready(&status) {
                    return Err(Unchecked::No(NO_MODEL.to_owned()));
                }
                let engine = engine(&status);
                let live = engine.live && !self.options.after_only;
                Ok(live.then_some(engine.live_pcm16))
            }
        }
    }

    /// Sends the recording once it is over, and once more each time that is asked for.
    async fn whole(self, mut sound: Sound, mut feed: mpsc::UnboundedReceiver<Feed>) {
        while !sound.finished {
            match feed.recv().await {
                Some(fed) => sound.take(fed),
                None => return,
            }
        }
        loop {
            let Some(written) = unless_dropped(&mut feed, self.upload(&sound.samples)).await else {
                return;
            };
            match written {
                Ok(text) => return self.wires.tell(self.number, Heard::Transcript(text)),
                Err(message) => self.wires.fail(self.number, message, true),
            }
            loop {
                match feed.recv().await {
                    Some(Feed::Again) => break,
                    Some(_) => {}
                    None => return,
                }
            }
        }
    }

    async fn upload(&self, samples: &[f32]) -> Result<String, String> {
        let (path, patience) = match self.way {
            Way::Server => ("/api/voice/transcribe".to_owned(), ENGINE_PATIENCE),
            Way::Cloud(provider) => {
                let mut path = format!("/api/voice/cloud/{}/transcribe", provider.id());
                if provider == Provider::Openrouter {
                    let model: String = byte_serialize(OPENROUTER_MODEL.as_bytes()).collect();
                    path = format!("{path}?model={model}");
                }
                (path, CLOUD_PATIENCE)
            }
        };
        let body = request_body(samples, &self.options, self.pcm16);
        let answer = self
            .wires
            .request(Method::POST, &path, body, patience)
            .await;
        let failed = || NOT_WRITTEN.to_owned();
        let (worked, answer) = answer.map_err(|missed| match missed {
            Missed::NotSent(why) => why,
            Missed::Lost => failed(),
        })?;
        if worked {
            return answer["text"]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(failed);
        }
        match (self.way, answer["_tag"].as_str()) {
            (Way::Cloud(provider), Some("CloudSpeechError")) => Err(cloud_refusal(
                provider,
                answer["reason"].as_str().unwrap_or_default(),
            )),
            _ => Err(failed()),
        }
    }

    /// The address of the live socket, with a ticket that opens it once.
    async fn socket_address(wires: &Wires) -> Result<Option<String>, Missed> {
        let path = "/api/auth/websocket-ticket/media";
        let answer = wires.request(Method::POST, path, Vec::new(), PATIENCE);
        let (worked, answer) = answer.await?;
        let ticket = answer["ticket"].as_str().filter(|_| worked);
        Ok(ticket.map(|ticket| {
            let ticket: String = byte_serialize(ticket.as_bytes()).collect();
            format!("/ws/voice?wsTicket={ticket}")
        }))
    }

    /// Writes the words down while they are said (`openSpeechStream`). Gives the recording back if
    /// it has to be sent whole.
    async fn live(
        &self,
        pcm16: bool,
        mut sound: Sound,
        mut feed: mpsc::UnboundedReceiver<Feed>,
    ) -> Option<(Sound, mpsc::UnboundedReceiver<Feed>)> {
        let number = self.number;
        // The ticket is good only where it was given.
        let wires = self.wires.pinned();
        let Some(address) = hearing(&mut feed, &mut sound, Self::socket_address(&wires)).await
        else {
            return None;
        };
        let address = match address {
            Ok(Some(address)) => address,
            Ok(None) => {
                self.wires.fail(number, NOT_PREPARED, false);
                return None;
            }
            Err(_) => return Some((sound, feed)),
        };
        let connect = wires.keys.socket(&address, false);
        let connect = tokio::time::timeout(PATIENCE, connect);
        let Some(socket) = hearing(&mut feed, &mut sound, connect).await else {
            return None;
        };
        let Ok(Ok(mut socket)) = socket else {
            if !self.wires.keys.reachable().await {
                return Some((sound, feed));
            }
            let message = "Could not connect to live transcription.";
            self.wires.fail(number, message, false);
            return None;
        };

        let encode = |samples: &[f32]| -> Vec<u8> {
            if pcm16 {
                s16le(samples)
            } else {
                samples
                    .iter()
                    .flat_map(|sample| sample.to_le_bytes())
                    .collect()
            }
        };
        // The sound is kept too: without the server it is sent whole, later.
        let mut pending: VecDeque<u8> = encode(&sound.samples).into();
        let mut start = json!({ "type": "start", "options": self.options.value() });
        if pcm16 {
            start["audioEncoding"] = json!("pcm16");
        }
        let start = Frame::text(talia_json::stringify(&start));
        if socket.send(start).await.is_err() {
            return Some((sound, feed));
        }
        let (mut ready, mut owed, mut finish_sent, mut revision) = (false, 0_u32, false, -1_i64);
        let mut deadline = Instant::now() + SILENCE;
        let failed = loop {
            if ready && !finish_sent {
                let mut broken = false;
                while owed < WINDOW && !pending.is_empty() && !broken {
                    let size = pending.len().min(LARGEST_FRAME);
                    let chunk: Vec<u8> = pending.drain(..size).collect();
                    broken = socket.send(Frame::binary(chunk)).await.is_err();
                    owed += 1;
                    deadline = Instant::now() + SILENCE;
                }
                // The server takes frames in order: finish follows the last sound at once.
                if sound.finished && pending.is_empty() && !broken {
                    let finish = Frame::text(r#"{"type":"finish"}"#);
                    broken = socket.send(finish).await.is_err();
                    finish_sent = true;
                    deadline = Instant::now() + SILENCE;
                }
                if broken {
                    break CLOSED.to_owned();
                }
            }
            tokio::select! {
                () = self.wires.keys.lost() => return Some((sound, feed)),
                fed = feed.recv() => match fed {
                    Some(Feed::Audio(samples)) if !sound.finished => {
                        pending.extend(encode(&samples));
                        sound.samples.extend_from_slice(&samples);
                    }
                    Some(Feed::Finish) => sound.finished = true,
                    Some(_) => {}
                    None => return None,
                },
                message = socket.next() => {
                    let text = match message {
                        Some(Ok(Frame::Text(text))) => text,
                        Some(Ok(Frame::Close(_)) | Err(_)) | None => break CLOSED.to_owned(),
                        Some(Ok(_)) => continue,
                    };
                    let event: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                    match event["type"].as_str() {
                        Some("ready") if !ready => ready = true,
                        Some("update") => {
                            let next = event["revision"].as_i64().unwrap_or(-1);
                            if owed == 0 || next < revision {
                                break UNEXPECTED.to_owned();
                            }
                            revision = next;
                            owed -= 1;
                            deadline = Instant::now() + SILENCE;
                            if let Some(heard) = event["text"].as_object() {
                                let part = |name: &str| {
                                    let part = heard.get(name).and_then(Value::as_str);
                                    part.unwrap_or_default().to_owned()
                                };
                                let partial = Heard::Partial {
                                    committed: part("committed"),
                                    tentative: part("tentative"),
                                };
                                self.wires.tell(number, partial);
                            }
                        }
                        Some("finished") if finish_sent => {
                            let text = event["text"].as_str().unwrap_or_default().to_owned();
                            let _ = socket.close(None).await;
                            self.wires.tell(number, Heard::Transcript(text));
                            return None;
                        }
                        Some("error") => {
                            let message = event["message"].as_str().unwrap_or(UNEXPECTED);
                            break message.to_owned();
                        }
                        _ => break UNEXPECTED.to_owned(),
                    }
                },
                () = tokio::time::sleep_until(deadline), if !ready || owed > 0 || finish_sent => {
                    break "Live transcription stopped responding.".to_owned();
                },
            }
        };
        let _ = socket.close(None).await;
        // A socket that broke because the server cannot be had any more costs no recording.
        if failed == CLOSED && !self.wires.keys.reachable().await {
            return Some((sound, feed));
        }
        self.wires.fail(number, failed, false);
        None
    }
}
