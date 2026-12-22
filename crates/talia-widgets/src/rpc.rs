//! The `homeWidgets.*` methods (`ws.ts`). The server decodes each payload with
//! upstream's schema before it arrives here.

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Registry, RpcError, RpcRequest, RpcSink, Streaming};
use talia_contracts_rpc::{HomeWidgetApplyEditsInput, HomeWidgetDeleteInput};

use crate::service::{WidgetError, Widgets};

pub(crate) fn register(app: &mut Registry, widgets: &Widgets) {
    app.stream("homeWidgets.subscribe", Subscribe(widgets.clone()));
    let service = widgets.clone();
    app.unary("homeWidgets.applyEdits", move |request| {
        let widgets = service.clone();
        async move {
            let input: HomeWidgetApplyEditsInput = read(request)?;
            widgets.apply_edits(input).await.map_err(refuse)
        }
    });
    let service = widgets.clone();
    app.unary("homeWidgets.delete", move |request| {
        let widgets = service.clone();
        async move {
            let input: HomeWidgetDeleteInput = read(request)?;
            let id = input.id.as_str().to_owned();
            widgets.delete(id).await.map_err(refuse)
        }
    });
}

fn read<T: serde::de::DeserializeOwned>(request: RpcRequest) -> Result<T, RpcError> {
    serde_json::from_value(request.payload)
        .map_err(|error| RpcError::Die(format!("Invalid Home Screen widget request: {error}")))
}

fn refuse(error: WidgetError) -> RpcError {
    RpcError::Fail(error.wire())
}

/// The list, then the list again after each change.
struct Subscribe(Widgets);

#[async_trait]
impl Streaming for Subscribe {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        // Before the first read, so that no change is missed.
        let mut changes = self.0.changes();
        loop {
            let widgets: Vec<Value> = self.0.list().await.map_err(refuse)?;
            sink.send(vec![json!({ "widgets": widgets })]).await?;
            tokio::select! {
                () = request.cancelled.cancelled() => return Ok(()),
                changed = changes.changed() => if changed.is_err() {
                    return Ok(());
                },
            }
        }
    }
}
