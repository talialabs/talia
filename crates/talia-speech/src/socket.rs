//! `/ws/voice` (`stream.ts`): live dictation. The first frame says what to
//! write down and how, then come frames of audio. Nothing here can write them
//! down, so every start is answered as upstream answers one that failed.

use std::sync::Arc;

use axum::extract::ws::{CloseFrame, Message, Utf8Bytes, WebSocket, WebSocketUpgrade, close_code};
use axum::extract::{FromRequestParts, Request};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, get};
use serde_json::{Value, json};
use talia_auth::{Connection, TicketUse};
use talia_contracts::AuthEnvironmentScope as Scope;

use crate::http::Speech;

/// The largest frame upstream reads: the options.
const MAX_FRAME: usize = 300_000;
/// How long a socket may say nothing.
const IDLE: std::time::Duration = std::time::Duration::from_secs(15);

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
fn command(text: &str) -> Option<&'static str> {
    let command = serde_json::from_str::<Value>(text).ok()?;
    match command.get("type")?.as_str()? {
        "start" => Some("start"),
        "finish" => Some("finish"),
        _ => None,
    }
}

async fn serve(speech: Arc<Speech>, mut socket: WebSocket, connection: Connection) {
    let clock = Arc::clone(&speech.env.get().clock);
    let first = tokio::select! {
        () = connection.ended.cancelled() => None,
        () = clock.sleep(IDLE) => None,
        message = socket.recv() => message.and_then(Result::ok),
    };
    let failed = "Live transcription failed. Please try recording again.";
    let message = match first {
        Some(Message::Text(text)) => match command(&text) {
            Some("finish") => Some("Start speech transcription before finishing."),
            _ => Some(failed),
        },
        Some(Message::Binary(_)) => Some("Start speech transcription before sending audio."),
        Some(Message::Ping(_) | Message::Pong(_) | Message::Close(_)) | None => None,
    };
    if let Some(message) = message {
        let answer = json!({ "type": "error", "message": message }).to_string();
        if socket.send(Message::text(answer)).await.is_err() {
            return;
        }
    }
    let close = CloseFrame {
        code: close_code::POLICY,
        reason: Utf8Bytes::from_static("Speech stream ended"),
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
