//! The dictation socket against what upstream sent on it.

use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::http::header;

use crate::server::Server;

const EXPECTED: &str = include_str!("../upstream/expected.json");

#[tokio::test]
async fn closes_a_stream_as_upstream_does() -> anyhow::Result<()> {
    let server = Server::new()?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let router = server.router();
    let serving = tokio::spawn(async move { axum::serve(listener, router).await });

    let expected: Value = serde_json::from_str(EXPECTED)?;
    let cases = expected["socket"].as_array().map_or(&[][..], Vec::as_slice);
    assert!(!cases.is_empty());
    for case in cases {
        let name = &case["name"];
        let mut request = format!("ws://{address}/ws/voice").into_client_request()?;
        let headers = request.headers_mut();
        headers.insert(header::AUTHORIZATION, "Bearer full".parse()?);
        let (mut socket, _) = tokio_tungstenite::connect_async(request).await?;
        for frame in case["frames"].as_array().into_iter().flatten() {
            let frame = match frame {
                Value::String(_) => Message::binary(vec![0; 640]),
                command => Message::text(command.to_string()),
            };
            socket.send(frame).await?;
        }
        let mut received = Vec::new();
        let mut closed = Value::Null;
        while let Some(message) = socket.next().await {
            match message? {
                Message::Text(text) => received.push(serde_json::from_str::<Value>(&text)?),
                Message::Close(Some(frame)) => {
                    let code = u16::from(frame.code);
                    closed = json!({ "code": code, "reason": frame.reason.as_str() });
                }
                _ => {}
            }
        }
        assert_eq!(Value::from(received), case["received"], "{name}");
        assert_eq!(closed, case["closed"], "{name}");
    }

    // Who may not operate is refused before the upgrade.
    let mut request = format!("ws://{address}/ws/voice").into_client_request()?;
    let headers = request.headers_mut();
    headers.insert(header::AUTHORIZATION, "Bearer read".parse()?);
    assert!(tokio_tungstenite::connect_async(request).await.is_err());
    serving.abort();
    Ok(())
}
