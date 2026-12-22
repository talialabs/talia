//! Opening a file or folder in an editor or the file manager of the server's
//! machine: `shell.openInEditor`, and the server config's `availableEditors`
//! and file manager fields.

mod discover;
mod find;
mod host;
mod launch;
mod lookup;
mod run;
mod table;

use std::sync::Arc;

use futures_util::StreamExt as _;
use futures_util::stream::{self, BoxStream};
use serde_json::{Map, Value, json};
use talia_app::{
    ClientSession, ConfigPart, ConfigParts, Feature, Phase, Registry, RpcError, RpcRequest,
};
use talia_contracts_rpc::LaunchEditorInput;
use talia_kernel::Env;

pub use discover::Editors;
pub use host::{Host, Platform};
pub use launch::{Error, Launch, Plan, SpawnFailure};

/// The config fields, and the event that brings a later look to a client that
/// takes changes of single fields.
struct Shown(Arc<Editors>);

impl ConfigPart for Shown {
    fn current(&self, _: &ClientSession, _: &Value) -> Map<String, Value> {
        self.0.watch().borrow().clone().unwrap_or_default()
    }

    fn events(&self, _: &ClientSession, input: &Value) -> BoxStream<'static, Value> {
        self.0.refresh();
        // Upstream sends the others a whole snapshot, which no part can make.
        if input["discoveryDeltas"] != true {
            return Box::pin(stream::empty());
        }
        let mut found = self.0.watch();
        let seen = found.borrow_and_update().clone();
        let changes = stream::unfold((found, seen), |(mut found, seen)| async move {
            loop {
                let now = found.borrow_and_update().clone();
                if now != seen
                    && let Some(fields) = &now
                {
                    let event = json!({
                        "version": 1, "type": "discoveryUpdated", "payload": fields,
                    });
                    return Some((event, (found, now)));
                }
                found.changed().await.ok()?;
            }
        });
        changes.boxed()
    }
}

#[derive(Default)]
pub struct EditorsFeature {
    /// The machine of a test; this one's without it.
    pub host: Option<Host>,
}

impl Feature for EditorsFeature {
    fn name(&self) -> &'static str {
        "editors"
    }

    fn register(&self, app: &mut Registry) {
        let host = self.host.clone().unwrap_or_else(Host::current);
        let editors = Editors::new(host, app.needs::<Env>());
        app.slot::<ConfigParts>()
            .0
            .push(Arc::new(Shown(Arc::clone(&editors))));
        let service = Arc::clone(&editors);
        app.unary("shell.openInEditor", move |request: RpcRequest| {
            let editors = Arc::clone(&service);
            async move {
                let input: LaunchEditorInput = serde_json::from_value(request.payload)
                    .map_err(|error| RpcError::Die(error.to_string()))?;
                let opened = editors.open(&input).await;
                opened
                    .map(|()| Value::Null)
                    .map_err(|error| RpcError::Fail(error.wire()))
            }
        });
        app.on_start(Phase::Background, move |_| {
            editors.refresh();
            std::future::ready(Ok(()))
        });
    }
}
