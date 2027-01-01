//! The socket of one tab: pictures in, input out. It runs beside the RPC socket, with the same
//! session.
//!
//! A picture is decoded here and handed to [`Paint`], so a new one costs the window no more than
//! drawing it. The server is answered after that, which is how it learns how fast to send, and it
//! sends only when the page changes.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;

use crate::keys::{Keys, Unopened};
use crate::own_words;

/// Draws a picture (a JPEG) where the window shows it, and returns its size.
pub type Paint = Arc<dyn Fn(&[u8]) -> Option<(u32, u32)> + Send + Sync>;

/// What is to be watched.
#[derive(Clone)]
pub struct Watch {
    /// The path and query of the socket.
    pub path: String,
    pub paint: Paint,
}

impl fmt::Debug for Watch {
    fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(to, "Watch {}", self.path)
    }
}

/// What a watched socket has to say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Seen {
    /// Connected, or connected again.
    Open,
    /// The first picture, or one of another size than the one before.
    Size(u32, u32),
    Said(Value),
    /// The connection broke. It is tried again.
    Lost,
    /// It is not tried again: the tab is gone, or the server refuses.
    Over {
        code: u16,
        reason: String,
    },
}

/// The tab closed.
pub const GONE: u16 = 4404;
/// The server's browser cannot start.
pub const UNAVAILABLE: u16 = 4500;
/// The server refused the session.
pub const REFUSED: u16 = 4401;
/// The server's machine has to be set up for the browser once
/// (`PREVIEW_STREAM_HOST_SETUP_CLOSE_CODE`).
pub const SET_UP_THE_HOST: u16 = 4503;
/// A device pool took the device back.
pub const LEASE_ENDED: u16 = 4001;
const POLICY: u16 = 1008;
/// The server has no socket at this address: it is one from before what was asked of it. Our own
/// number, which no server sends.
pub const NOT_SERVED: u16 = 4999;
/// As the web app waits.
const FIRST_WAIT: Duration = Duration::from_millis(500);
const LONGEST_WAIT: Duration = Duration::from_secs(10);
const OPEN_TIMEOUT: Duration = Duration::from_secs(30);
const ACK: &str = r#"{"type":"ack"}"#;

/// What the person has to do on the server's machine (`decodeHostSetup`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostSetup {
    /// The host has no sandbox for the browser; otherwise it lacks libraries.
    pub sandbox: bool,
    pub command: String,
}

/// The setup that the reason of a [`SET_UP_THE_HOST`] close asks for.
#[must_use]
pub fn host_setup(reason: &str) -> HostSetup {
    let told: Value = serde_json::from_str(reason).unwrap_or_default();
    match (told["need"].as_str(), told["command"].as_str()) {
        (Some(need @ ("sandbox" | "libraries")), Some(command)) => HostSetup {
            sandbox: need == "sandbox",
            command: command.to_owned(),
        },
        _ => HostSetup {
            sandbox: true,
            command: "sudo npx t3 browser setup".to_owned(),
        },
    }
}

/// How the messages of a socket are framed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Framing {
    /// The browser's: a binary message is a picture, answered with an acknowledgement.
    Pictures,
    /// Text both ways, as an emulator's input has it, and binary messages of video: each is handed
    /// to [`Watch::paint`] as it arrives, which must not take long.
    Video,
    /// serve-sim's: binary both ways, a tag byte and JSON. What arrives is `Said` as
    /// `{"tag", "value"}`.
    Tagged,
}

/// The sockets that are being watched, by the caller's numbers.
#[derive(Default)]
pub(crate) struct Watches(HashMap<u64, mpsc::UnboundedSender<String>>);

impl Watches {
    pub(crate) fn start(
        &mut self,
        number: u64,
        keys: Keys,
        watch: Watch,
        tell: impl Fn(Seen) + Send + Sync + 'static,
    ) {
        let (outbox, inbox) = mpsc::unbounded_channel();
        self.0.insert(number, outbox);
        tokio::spawn(run(keys, watch, Framing::Pictures, inbox, tell));
    }

    /// Something else that is watched and told by the same numbers, such as a device's screen.
    pub(crate) fn add(&mut self, number: u64, outbox: mpsc::UnboundedSender<String>) {
        self.0.insert(number, outbox);
    }

    pub(crate) fn send(&self, number: u64, message: String) {
        if let Some(to) = self.0.get(&number) {
            // A socket that is over takes nothing.
            let _ = to.send(message);
        }
    }

    /// Its task ends by itself, as nobody can send to it any more.
    pub(crate) fn stop(&mut self, number: u64) {
        self.0.remove(&number);
    }
}

/// How a connection ended.
enum End {
    /// The caller wants no more.
    Stopped,
    Lost,
    Over {
        code: u16,
        reason: String,
    },
}

/// Runs until the sender of `inbox` is dropped, or the server refuses. It has a socket only while
/// the client is connected.
pub(crate) async fn run(
    keys: Keys,
    watch: Watch,
    framing: Framing,
    mut inbox: mpsc::UnboundedReceiver<String>,
    tell: impl Fn(Seen),
) {
    let mut wait = FIRST_WAIT;
    let mut size = None;
    loop {
        // What is sent without a connection was meant for what was on the screen: it is dropped.
        let mut connected = std::pin::pin!(keys.connected());
        let mut waited = false;
        loop {
            tokio::select! {
                biased;
                up = &mut connected => match up {
                    Ok(_) => break,
                    Err(_) => return,
                },
                message = inbox.recv() => if message.is_none() {
                    return;
                },
            }
            waited = true;
        }
        if waited {
            wait = FIRST_WAIT;
        }
        let watched = (&watch, framing);
        let ended = tokio::select! {
            ended = connection(&keys, watched, &mut inbox, &tell, &mut size, &mut wait) => ended,
            () = keys.lost() => End::Lost,
        };
        match ended {
            End::Stopped => return,
            End::Over { code, reason } => {
                tell(Seen::Over { code, reason });
                return;
            }
            End::Lost => tell(Seen::Lost),
        }
        // Waits, and drops what is sent meanwhile: it was meant for what was on the screen.
        let until = tokio::time::Instant::now() + wait;
        loop {
            tokio::select! {
                () = tokio::time::sleep_until(until) => break,
                message = inbox.recv() => if message.is_none() {
                    return;
                },
            }
        }
        wait = (wait * 2).min(LONGEST_WAIT);
    }
}

async fn connection(
    keys: &Keys,
    (watch, framing): (&Watch, Framing),
    inbox: &mut mpsc::UnboundedReceiver<String>,
    tell: &impl Fn(Seen),
    size: &mut Option<(u32, u32)>,
    wait: &mut Duration,
) -> End {
    let opening = keys.socket(&watch.path, true);
    let opening = tokio::time::timeout(OPEN_TIMEOUT, opening);
    tokio::pin!(opening);
    let mut socket = loop {
        tokio::select! {
            opened = &mut opening => match opened {
                Ok(Ok(socket)) => break socket,
                Ok(Err(Unopened::SignIn(_))) => {
                    return End::Over { code: REFUSED, reason: String::new() };
                }
                Ok(Err(Unopened::Failed(why))) if not_served(&why.words) => {
                    return End::Over { code: NOT_SERVED, reason: String::new() };
                }
                _ => return End::Lost,
            },
            message = inbox.recv() => if message.is_none() {
                return End::Stopped;
            },
        }
    };
    tell(Seen::Open);
    if framing == Framing::Video {
        *wait = FIRST_WAIT;
    }
    // Set once the server has said why its browser cannot start.
    let mut why = None;
    // The picture being read, and the newest that came meanwhile.
    let mut reading: Option<JoinHandle<Option<(u32, u32)>>> = None;
    let mut newest: Option<tokio_tungstenite::tungstenite::Bytes> = None;
    loop {
        if reading.is_none()
            && let Some(data) = newest.take()
        {
            let paint = Arc::clone(&watch.paint);
            reading = Some(tokio::task::spawn_blocking(move || paint(&data)));
        }
        tokio::select! {
            painted = async {
                match &mut reading {
                    Some(reading) => reading.await,
                    None => std::future::pending().await,
                }
            } => {
                reading = None;
                if let Ok(Some(painted)) = painted
                    && size.replace(painted) != Some(painted)
                {
                    tell(Seen::Size(painted.0, painted.1));
                }
            }
            frame = socket.next() => match frame {
                Some(Ok(Message::Binary(data))) if framing == Framing::Tagged => {
                    if let Some((tag, rest)) = data.split_first() {
                        *wait = FIRST_WAIT;
                        let value: Value = serde_json::from_slice(rest).unwrap_or_default();
                        tell(Seen::Said(json!({"tag": tag, "value": value})));
                    }
                }
                Some(Ok(Message::Binary(data))) if framing == Framing::Video => {
                    (watch.paint)(&data);
                }
                Some(Ok(Message::Binary(data))) if framing == Framing::Pictures => {
                    // At once, as the server times the link by it.
                    if socket.send(Message::text(ACK)).await.is_err() {
                        return End::Lost;
                    }
                    // An empty one only does that.
                    if !data.is_empty() {
                        *wait = FIRST_WAIT;
                        newest = Some(data);
                    }
                }
                Some(Ok(Message::Text(text))) => {
                    if let Ok(value) = serde_json::from_str::<Value>(&text) {
                        if value["type"] == "unavailable" {
                            why = value["message"].as_str().map(str::to_owned);
                        }
                        // The message has the whole command, the close's reason a cut one.
                        if value["type"] == "hostSetup" {
                            why = Some(text.to_string());
                        }
                        tell(Seen::Said(value));
                    }
                }
                Some(Ok(Message::Close(frame))) => {
                    let (code, reason) = frame.map_or((0, String::new()), |frame| {
                        (frame.code.into(), frame.reason.as_str().to_owned())
                    });
                    let over = matches!(
                        code,
                        GONE | UNAVAILABLE | REFUSED | SET_UP_THE_HOST | POLICY
                    ) || code == LEASE_ENDED && framing != Framing::Pictures;
                    return if over {
                        let why = why.unwrap_or(reason);
                        End::Over { code, reason: own_words::said(&why).into_owned() }
                    } else {
                        End::Lost
                    };
                }
                Some(Ok(_)) => {}
                Some(Err(_)) | None => return End::Lost,
            },
            message = inbox.recv() => match message {
                Some(message) => {
                    let message = if framing == Framing::Tagged {
                        Message::binary(message.into_bytes())
                    } else {
                        Message::text(message)
                    };
                    if socket.send(message).await.is_err() {
                        return End::Lost;
                    }
                }
                None => {
                    let _ = socket.close(None).await;
                    return End::Stopped;
                }
            },
        }
    }
}

/// An address a server does not know is answered with "not found" or with its web app's page.
/// Anything else may pass, and is tried again.
fn not_served(why: &str) -> bool {
    let said = |status| why == crate::http::HttpError::Status(status).to_string();
    said(hyper::StatusCode::NOT_FOUND) || said(hyper::StatusCode::OK)
}
