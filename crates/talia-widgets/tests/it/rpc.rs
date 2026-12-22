//! The methods as the RPC socket calls them.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{App, Feature, Registry, RpcError, RpcRequest, RpcSink, SinkClosed, assemble};
use talia_widgets::WidgetsFeature;
use tokio::sync::mpsc;

use crate::support::Server;

struct Provides(Arc<talia_store::Store>, Arc<talia_kernel::Env>);

impl Feature for Provides {
    fn name(&self) -> &'static str {
        "test"
    }

    fn register(&self, app: &mut Registry) {
        app.provides(Arc::clone(&self.0));
        app.provides(Arc::clone(&self.1));
    }
}

async fn app() -> (Server, App) {
    let server = Server::start().await;
    let provides = Provides(Arc::clone(&server.store), Arc::clone(&server.env));
    let app = assemble(&[&provides, &WidgetsFeature]).unwrap();
    server
        .sql(
            "INSERT INTO home_widgets VALUES
               ('w1', 'Game', '[{\"type\":\"counter\",\"label\":\"Home\",\"value\":1}]', NULL,
                '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z'),
               ('w2', 'Note', '[{\"type\":\"text\",\"text\":\"x\"}]', 'thread-1',
                '2026-01-01T00:00:00.000Z', '2025-12-31T00:00:00.000Z')"
                .to_owned(),
        )
        .await;
    (server, app)
}

struct Chunks(mpsc::UnboundedSender<Value>);

#[async_trait]
impl RpcSink for Chunks {
    async fn send(&mut self, items: Vec<Value>) -> Result<(), SinkClosed> {
        for item in items {
            self.0.send(item).map_err(|_| SinkClosed)?;
        }
        Ok(())
    }
}

fn titles(list: &Value) -> Vec<&str> {
    list["widgets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|widget| widget["title"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn a_subscription_lists_again_after_each_change() {
    let (_server, app) = app().await;
    let app = Arc::new(app);
    let request = RpcRequest::local("homeWidgets.subscribe", json!({}));
    let cancelled = request.cancelled.clone();
    let (sender, mut lists) = mpsc::unbounded_channel();
    let subscriber = tokio::spawn({
        let app = Arc::clone(&app);
        async move { app.rpc.stream(request, &mut Chunks(sender)).await }
    });
    assert_eq!(titles(&lists.recv().await.unwrap()), ["Game", "Note"]);

    let edited = app
        .rpc
        .call(RpcRequest::local(
            "homeWidgets.applyEdits",
            json!({ "id": "w1", "items": [], "counters": [{ "element": 0, "label": "Home", "value": 7 }] }),
        ))
        .await
        .unwrap();
    assert_eq!(edited["applied"], 1);
    let list = lists.recv().await.unwrap();
    assert_eq!(list["widgets"][0]["elements"][0]["value"], 7);
    assert_eq!(list["widgets"][0]["updatedAt"], edited["updatedAt"]);

    let deleted = app
        .rpc
        .call(RpcRequest::local(
            "homeWidgets.delete",
            json!({ "id": "w1" }),
        ))
        .await
        .unwrap();
    assert_eq!(deleted, json!({ "id": "w1" }));
    assert_eq!(titles(&lists.recv().await.unwrap()), ["Note"]);

    cancelled.cancel();
    subscriber.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_change_that_did_not_happen_sends_nothing() {
    let (_server, app) = app().await;
    let request = RpcRequest::local("homeWidgets.subscribe", json!({}));
    let cancelled = request.cancelled.clone();
    let (sender, mut lists) = mpsc::unbounded_channel();
    let subscription = async {
        app.rpc.stream(request, &mut Chunks(sender)).await.unwrap();
    };
    let calls = async {
        lists.recv().await.unwrap();
        let skipped = app
            .rpc
            .call(RpcRequest::local(
                "homeWidgets.applyEdits",
                json!({ "id": "w1", "items": [], "counters": [{ "element": 0, "label": "Away", "value": 7 }] }),
            ))
            .await
            .unwrap();
        assert_eq!(skipped, json!({ "applied": 0 }));
        let refused = app
            .rpc
            .call(RpcRequest::local(
                "homeWidgets.delete",
                json!({ "id": "w9" }),
            ))
            .await;
        assert_eq!(
            refused,
            Err(RpcError::Fail(json!({
                "_tag": "HomeWidgetError",
                "message": "No Home Screen widget has id w9.",
                "widgetId": "w9",
            })))
        );
        cancelled.cancel();
    };
    tokio::join!(subscription, calls);
    assert!(lists.try_recv().is_err());
}
