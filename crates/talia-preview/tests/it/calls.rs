//! The calls as the registry answers them.

use futures_util::StreamExt as _;
use serde_json::{Value, json};
use talia_app::{RpcError, RpcRequest, RpcSink, SinkClosed};
use tokio::sync::mpsc;

use crate::support::{PATIENCE, Server};

struct Sink(mpsc::UnboundedSender<Value>);

#[async_trait::async_trait]
impl RpcSink for Sink {
    async fn send(&mut self, items: Vec<Value>) -> Result<(), SinkClosed> {
        for item in items {
            self.0.send(item).map_err(|_| SinkClosed)?;
        }
        Ok(())
    }
}

#[tokio::test]
async fn a_tab_is_opened_resized_adjusted_and_closed_with_its_events() -> anyhow::Result<()> {
    let server = std::sync::Arc::new(Server::start(None).await?);
    let (sender, receiver) = mpsc::unbounded_channel();
    let request = RpcRequest::local("subscribePreviewEvents", json!({}));
    let cancelled = request.cancelled.clone();
    let streaming = std::sync::Arc::clone(&server);
    let events =
        tokio::spawn(async move { streaming.app.rpc.stream(request, &mut Sink(sender)).await });
    // The subscription is taken when the task first runs.
    tokio::task::yield_now().await;
    let mut events_seen = tokio_stream(receiver);

    let failed = |error: RpcError| anyhow::anyhow!("{error:?}");
    let opened = server
        .call(
            "preview.open",
            json!({ "threadId": " t1 ", "url": "localhost:5173" }),
        )
        .await
        .map_err(failed)?;
    assert_eq!(opened["threadId"], "t1");
    assert_eq!(opened["navStatus"]["url"], "http://localhost:5173/");
    let tab = opened["tabId"].clone();
    let resized = server
        .call(
            "preview.resize",
            json!({ "threadId": "t1", "tabId": tab,
                "viewport": { "_tag": "freeform", "width": 800, "height": 600 } }),
        )
        .await
        .map_err(failed)?;
    assert_eq!(resized["viewport"]["width"], 800);
    server
        .call(
            "preview.adjust",
            json!({ "threadId": "t1", "tabId": tab, "zoomFactor": 1.5, "colorScheme": "dark" }),
        )
        .await
        .map_err(failed)?;
    server
        .call(
            "preview.reportStatus",
            json!({ "threadId": "t1", "tabId": tab, "canGoBack": true, "canGoForward": false,
                "navStatus": { "_tag": "Success", "url": "http://localhost:5173/", "title": "App" } }),
        )
        .await
        .map_err(failed)?;
    server
        .call("preview.close", json!({ "threadId": "t1" }))
        .await
        .map_err(failed)?;

    for expected in ["opened", "resized", "resized", "navigated", "closed"] {
        let event = tokio::time::timeout(PATIENCE, events_seen.next()).await?;
        let event = event.ok_or_else(|| anyhow::anyhow!("the stream ended"))?;
        assert_eq!(event["type"], expected, "{event}");
    }
    cancelled.cancel();
    events.await?.map_err(failed)?;
    Ok(())
}

fn tokio_stream(
    receiver: mpsc::UnboundedReceiver<Value>,
) -> impl futures_util::Stream<Item = Value> + Unpin {
    Box::pin(futures_util::stream::unfold(
        receiver,
        |mut receiver| async {
            let item = receiver.recv().await?;
            Some((item, receiver))
        },
    ))
}

#[tokio::test]
async fn a_client_speaks_for_no_server_tab_and_opens_only_web_addresses() -> anyhow::Result<()> {
    let server = Server::start(None).await?;
    let tab = server.open_tab("localhost:1").await?;
    let report = json!({ "threadId": "t1", "tabId": tab, "canGoBack": false,
        "canGoForward": false, "navStatus": { "_tag": "Idle" } });
    assert_eq!(
        server.call("preview.reportStatus", report).await,
        Err(RpcError::Fail(
            json!({ "_tag": "PreviewControlRequiredError", "tabId": tab })
        ))
    );
    let refused = server
        .call(
            "preview.open",
            json!({ "threadId": "t1", "url": "file:///etc/passwd", "runtime": "server" }),
        )
        .await;
    let Err(RpcError::Fail(error)) = refused else {
        panic!("opened: {refused:?}");
    };
    assert_eq!(error["_tag"], "PreviewInvalidUrlError");
    assert_eq!(error["protocol"], "file:");
    for outside in [
        json!({ "threadId": "t1", "zoomFactor": 1.3 }),
        json!({ "threadId": "" }),
        json!({ "threadId": "t1", "viewport": { "_tag": "freeform", "width": 10, "height": 600 } }),
    ] {
        let answer = server.call("preview.open", outside.clone()).await;
        assert!(
            matches!(answer, Err(RpcError::Die(_))),
            "{outside} {answer:?}"
        );
    }
    server.stop().await
}

/// The native app asks for the page of a file by the address it reaches the
/// server at, which the server's own browser may not reach.
#[tokio::test]
async fn a_page_held_out_of_sight_is_asked_of_this_server_itself() -> anyhow::Result<()> {
    let server = Server::start(None).await?;
    let near = format!(
        "http://127.0.0.1:{}/api/assets/t/a%20b.html?x=1",
        server.address.port()
    );
    let far = "https://behind.a.forward:9/api/assets/t/a%20b.html?x=1";
    for (url, reveal, asked) in [
        (far, Some(false), near.as_str()),
        (far, None, far),
        (
            "https://elsewhere.test/page",
            Some(false),
            "https://elsewhere.test/page",
        ),
    ] {
        let mut payload = json!({ "threadId": "t1", "url": url, "runtime": "server" });
        if let Some(reveal) = reveal {
            payload["reveal"] = reveal.into();
        }
        let opened = server.call("preview.open", payload).await;
        let opened = opened.map_err(|error| anyhow::anyhow!("{error:?}"))?;
        assert_eq!(opened["navStatus"]["url"], asked, "{opened}");
    }
    server.stop().await
}

/// talia's own field, which the native app sends: upstream's clients do not, and see no other answer.
#[tokio::test]
async fn a_tab_can_be_kept_from_the_app() -> anyhow::Result<()> {
    let server = Server::start(None).await?;
    for (more, headless) in [
        (json!({}), None),
        (json!({ "headless": false }), None),
        (json!({ "headless": true }), Some(&json!(true))),
        // One that a client draws is nobody else's.
        (
            json!({ "headless": true, "runtime": "desktop" }),
            None,
        ),
    ] {
        let mut payload = json!({ "threadId": "t1", "runtime": "server" });
        for (key, value) in more.as_object().into_iter().flatten() {
            payload[key] = value.clone();
        }
        let opened = server.call("preview.open", payload).await;
        let opened = opened.map_err(|error| anyhow::anyhow!("{error:?}"))?;
        // Not even as `null`: an answer without it is the one of before.
        assert_eq!(opened.get("headless"), headless, "{opened}");
    }
    server.stop().await
}
