//! One call on the server's `/ws`, as Effect's `RpcClient` makes it with JSON
//! messages: for what a command can only learn there.

use std::ops::ControlFlow;
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use talia_prims::{Clock, timeout};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use url::Url;

/// Upstream's limit on the whole of it.
const PATIENCE: Duration = Duration::from_secs(30);
/// More than any answer a command asks for.
const MAX_MESSAGE: usize = 256 * 1024 * 1024;
const ID: &str = "0";

/// Why nothing came of a call. The commands say the same for all of these.
#[derive(Debug, thiserror::Error)]
pub(crate) enum RpcError {
    #[error("{0}")]
    Socket(String),
    #[error("the server refused the call: {0}")]
    Refused(String),
    #[error("no answer in time")]
    Late,
    #[error("the call ended without what was asked for")]
    Ended,
}

fn socket(error: impl std::fmt::Display) -> RpcError {
    RpcError::Socket(error.to_string())
}

/// Calls `method` of the server at `origin` and gives `take` each value of the
/// answer until it has what it wants: the one value of a call, or the items of
/// a stream.
pub(crate) async fn call<T: Send>(
    clock: &dyn Clock,
    origin: &str,
    query: &str,
    token: &str,
    method: &str,
    payload: Value,
    mut take: impl FnMut(Value) -> ControlFlow<T> + Send,
) -> Result<T, RpcError> {
    let exchange = async {
        let url = Url::parse(origin).map_err(socket)?;
        if url.scheme() != "http" {
            return Err(socket("the server is not on plain HTTP"));
        }
        let address = url.socket_addrs(|| Some(80)).map_err(socket)?;
        let stream = TcpStream::connect(address.as_slice())
            .await
            .map_err(socket)?;
        let mut request = format!("ws://{}/ws?{query}", url.authority())
            .into_client_request()
            .map_err(socket)?;
        let bearer = format!("Bearer {token}").parse().map_err(socket)?;
        request.headers_mut().insert("authorization", bearer);
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_MESSAGE))
            .max_frame_size(Some(MAX_MESSAGE));
        let (mut wire, _) =
            tokio_tungstenite::client_async_with_config(request, stream, Some(config))
                .await
                .map_err(socket)?;
        let asked = json!({
            "_tag": "Request",
            "id": ID,
            "tag": method,
            "payload": payload,
            "headers": [],
        });
        let text = |value: &Value| Message::text(talia_json::stringify(value));
        wire.send(text(&asked)).await.map_err(socket)?;
        while let Some(message) = wire.next().await {
            let Message::Text(message) = message.map_err(socket)? else {
                continue;
            };
            let message = talia_json::parse(&message).map_err(socket)?;
            // Several may come in one.
            let messages = match message {
                Value::Array(messages) => messages,
                message => vec![message],
            };
            for mut message in messages {
                let of_call = message["requestId"].as_str() == Some(ID);
                match message["_tag"].as_str() {
                    Some("Chunk") if of_call => {
                        let values = message["values"].take();
                        for value in values.as_array().cloned().unwrap_or_default() {
                            if let ControlFlow::Break(taken) = take(value) {
                                return Ok(taken);
                            }
                        }
                        // The server sends no more until this one is taken.
                        let ack = json!({ "_tag": "Ack", "requestId": ID });
                        wire.send(text(&ack)).await.map_err(socket)?;
                    }
                    Some("Exit") if of_call => {
                        let mut exit = message["exit"].take();
                        if exit["_tag"].as_str() != Some("Success") {
                            return Err(RpcError::Refused(talia_json::stringify(&exit)));
                        }
                        return match take(exit["value"].take()) {
                            ControlFlow::Break(taken) => Ok(taken),
                            ControlFlow::Continue(()) => Err(RpcError::Ended),
                        };
                    }
                    Some("Defect" | "ClientProtocolError") => {
                        return Err(RpcError::Refused(talia_json::stringify(&message)));
                    }
                    _ => {}
                }
            }
        }
        Err(RpcError::Ended)
    };
    timeout(clock, PATIENCE, exchange)
        .await
        .unwrap_or(Err(RpcError::Late))
}
