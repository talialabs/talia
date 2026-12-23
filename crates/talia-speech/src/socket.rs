//! `/ws/voice` (`stream.ts`): live dictation. The first frame says what to
//! write down and how, then come frames of audio, each answered with the text
//! so far.

use std::sync::Arc;

use axum::extract::ws::{CloseFrame, Message, Utf8Bytes, WebSocket, WebSocketUpgrade, close_code};
use axum::extract::{FromRequestParts, Request};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, get};
use serde::Deserialize as _;
use serde_json::{Map, Value, json};
use talia_auth::{Connection, TicketUse};
use talia_contracts::AuthEnvironmentScope as Scope;

use crate::engine::child::ChildError;
use crate::http::Speech;
use crate::live::{MAX_CHUNK, Stream, Wire};
use crate::upload::{Encoding, Options};

/// The largest frame upstream reads: the options.
const MAX_FRAME: usize = 300_000;
/// How long a socket may say nothing.
const IDLE: std::time::Duration = std::time::Duration::from_secs(15);
/// How long a frame may wait for its answer.
const STALLED: std::time::Duration = std::time::Duration::from_secs(8 * 15);

pub(crate) fn route(speech: &Arc<Speech>) -> MethodRouter {
    let speech = Arc::clone(speech);
    get(move |request: Request| connect(Arc::clone(&speech), request))
}

async fn connect(speech: Arc<Speech>, request: Request) -> Response {
    let (mut parts, _) = request.into_parts();
    let session = speech
        .auth
        .get()
        .authenticate_upgrade(&parts, TicketUse::Media)
        .await;
    // Upstream refuses with nothing but the status.
    let session = match session {
        Ok(session) => session,
        Err(refused) => return refused.status().into_response(),
    };
    if !session.has_scope(Scope::OrchestrationOperate.as_str()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let upgrade = match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
        Ok(upgrade) => upgrade,
        Err(refused) => return refused.into_response(),
    };
    let connection = speech.auth.get().connected(&session).await;
    upgrade
        .max_message_size(MAX_FRAME)
        .on_upgrade(move |socket| serve(speech, socket, connection))
}

/// What a text frame asks.
enum Command {
    Start(Box<Options>, Wire),
    Finish,
}

/// `SpeechStreamCommand`; `None` for anything else.
fn command(text: &str) -> Option<Command> {
    let mut command = talia_json::from_str::<Map<String, Value>>(text).ok()?;
    match command.get("type")?.as_str()? {
        "finish" => return Some(Command::Finish),
        "start" => {}
        _ => return None,
    }
    let encoding = match command.get("audioEncoding") {
        None => Encoding::Float32,
        Some(value) => match value.as_str()? {
            "float32" => Encoding::Float32,
            "pcm16" => Encoding::Pcm16,
            _ => return None,
        },
    };
    let partial_text = match command.get("partialText") {
        None => true,
        Some(value) => value.as_bool()?,
    };
    // Into an object first: serde would take an array for a struct too.
    let Value::Object(options) = command.remove("options")? else {
        return None;
    };
    let options = Options::deserialize(Value::Object(options)).ok()?;
    let wire = Wire {
        encoding,
        partial_text,
    };
    options
        .valid()
        .then(|| Command::Start(Box::new(options), wire))
}

/// What a frame is answered with, and whether the socket then closes.
enum Answer {
    Say(Value),
    Last(Value),
    Fail(&'static str),
}

const FAILED: &str = "Live transcription failed. Please try recording again.";

async fn receive(speech: &Speech, stream: &mut Option<Stream>, message: Message) -> Answer {
    let failed = |error: ChildError| {
        tracing::error!(%error, "live transcription failed");
        Answer::Fail(FAILED)
    };
    match message {
        Message::Text(text) => match command(&text) {
            None => Answer::Fail(FAILED),
            Some(Command::Start(..)) if stream.is_some() => {
                Answer::Fail("Speech stream already started.")
            }
            Some(Command::Start(options, wire)) => {
                match Stream::open(speech, *options, wire).await {
                    Ok(opened) => {
                        *stream = Some(opened);
                        Answer::Say(json!({ "type": "ready" }))
                    }
                    Err(error) => failed(error),
                }
            }
            Some(Command::Finish) => match stream.take() {
                None => Answer::Fail("Start speech transcription before finishing."),
                Some(open) => match open.finish().await {
                    Ok(text) => Answer::Last(json!({ "type": "finished", "text": text })),
                    Err(error) => failed(error),
                },
            },
        },
        Message::Binary(audio) if audio.len() > MAX_CHUNK => {
            Answer::Fail("Speech audio chunk is too large.")
        }
        Message::Binary(audio) => match stream {
            None => Answer::Fail("Start speech transcription before sending audio."),
            Some(open) => match open.feed(&audio).await {
                Ok(update) => {
                    let text = update.text.map(|(committed, tentative)| {
                        json!({ "committed": committed, "tentative": tentative })
                    });
                    let revision = update.revision;
                    Answer::Say(json!({ "type": "update", "revision": revision, "text": text }))
                }
                Err(error) => failed(error),
            },
        },
        // The caller hands on frames of data only.
        Message::Ping(_) | Message::Pong(_) | Message::Close(_) => Answer::Fail(FAILED),
    }
}

async fn say(socket: &mut WebSocket, event: &Value) -> bool {
    let Ok(text) = talia_json::to_string(event) else {
        return false;
    };
    socket.send(Message::text(text)).await.is_ok()
}

/// One socket owns one stream. Frames are answered in the order they came.
async fn serve(speech: Arc<Speech>, mut socket: WebSocket, connection: Connection) {
    let clock = Arc::clone(&speech.env.get().clock);
    let mut stream = None;
    let close = loop {
        let message = tokio::select! {
            () = connection.ended.cancelled() => break Some(close_code::POLICY),
            () = clock.sleep(IDLE) => break Some(close_code::POLICY),
            message = socket.recv() => message.and_then(Result::ok),
        };
        let message = match message {
            None | Some(Message::Close(_)) => break None,
            Some(Message::Ping(_) | Message::Pong(_)) => continue,
            Some(message) => message,
        };
        let answer = tokio::select! {
            () = connection.ended.cancelled() => break Some(close_code::POLICY),
            // The engine is stuck; the client gives up after the same time.
            () = clock.sleep(STALLED) => break Some(close_code::POLICY),
            answer = receive(&speech, &mut stream, message) => answer,
        };
        let (event, code) = match answer {
            Answer::Say(event) => (event, None),
            Answer::Last(event) => (event, Some(close_code::NORMAL)),
            Answer::Fail(message) => {
                let event = json!({ "type": "error", "message": message });
                (event, Some(close_code::POLICY))
            }
        };
        if !say(&mut socket, &event).await {
            break None;
        }
        if code.is_some() {
            break code;
        }
    };
    if let Some(stream) = stream {
        stream.abandon().await;
    }
    let Some(code) = close else {
        return;
    };
    let reason = if code == close_code::NORMAL {
        ""
    } else {
        "Speech stream ended"
    };
    let close = CloseFrame {
        code,
        reason: Utf8Bytes::from_static(reason),
    };
    // The other end may be gone already.
    if socket.send(Message::Close(Some(close))).await.is_ok() {
        // Its own close is read, so that the connection ends cleanly.
        tokio::select! {
            () = clock.sleep(IDLE) => {}
            () = async { while socket.recv().await.is_some() {} } => {}
        }
    }
    drop(connection);
}
