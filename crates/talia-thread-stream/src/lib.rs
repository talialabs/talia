//! One thread for a client: `subscribeThread`, its snapshot and then its
//! events, so that the web app can open a thread and watch it live, and the
//! HTTP routes the app reads the same thread from.

mod backlog;
mod coalesce;
pub mod command_output;
mod delta;
mod encode;
mod http;
mod input;
mod projection;
mod replay;
pub mod shared;
mod subscribe;
mod turn_item;
mod viewers;

use std::sync::Arc;

use serde::Serialize;
use talia_app::{
    ConfigParts, EnvironmentCapabilities, Feature, FixedConfig, Registry, RpcRequest, Unary,
};
use talia_kernel::{CommandOutput, EventSink, ThreadViewers};
use talia_model::{Event, ThreadId};
use talia_store::Store;

pub use command_output::{CommandOutputHub, SubscribeCommandOutput};
pub use projection::GetThreadProjection;
pub use subscribe::ThreadStream;
pub use turn_item::GetTurnItem;

#[derive(Debug, thiserror::Error)]
pub enum StreamError {
    #[error(transparent)]
    Sqlite(#[from] talia_store::rusqlite::Error),
    #[error(transparent)]
    Store(#[from] talia_store::Error),
    #[error(transparent)]
    Timeline(#[from] talia_timeline::Error),
    #[error(transparent)]
    Decode(#[from] serde_json::Error),
    #[error(transparent)]
    Json(#[from] talia_json::Error),
    #[error(transparent)]
    Events(#[from] talia_kernel::SinkError),
    /// The thread's record says it is deleted, which `getThreadProjection`
    /// finds itself where it reads no window.
    #[error("Thread {0} was deleted.")]
    Deleted(ThreadId),
}

/// An event on its way to one client, already cut for the wire.
#[derive(Clone, Debug)]
struct Live {
    sequence: i64,
    event: Event,
}

#[derive(Serialize)]
struct EventItem<'a> {
    kind: &'static str,
    sequence: i64,
    event: &'a Event,
}

impl Live {
    fn item(&self) -> EventItem<'_> {
        EventItem {
            kind: "event",
            sequence: self.sequence,
            event: &self.event,
        }
    }
}

/// Registers the thread stream.
#[derive(Clone, Copy, Debug, Default)]
pub struct ThreadStreamFeature;

impl Feature for ThreadStreamFeature {
    fn name(&self) -> &'static str {
        "thread-stream"
    }

    fn register(&self, app: &mut Registry) {
        app.slot::<EnvironmentCapabilities>()
            .announce(&["commandOutputStreaming"]);
        let handler = ThreadStream {
            store: app.needs::<Store>(),
            sink: app.needs::<dyn EventSink>(),
            transcripts: app.wants(),
            runs: app.wants(),
        };
        let viewers = Arc::new(viewers::Viewers::default());
        app.provides::<dyn ThreadViewers>(Arc::clone(&viewers) as Arc<dyn ThreadViewers>);
        let handler = viewers::Viewed {
            stream: handler,
            viewers,
        };
        app.stream("orchestration.subscribeThread", handler);
        let projection = projection::GetThreadProjection {
            store: app.needs::<Store>(),
            transcripts: app.wants(),
        };
        app.unary("orchestration.getThreadProjection", projection);
        let hub = Arc::new(CommandOutputHub::default());
        app.provides::<dyn CommandOutput>(Arc::clone(&hub) as Arc<dyn CommandOutput>);
        let output = SubscribeCommandOutput {
            store: app.needs::<Store>(),
            sink: app.needs::<dyn EventSink>(),
            hub: Arc::clone(&hub),
        };
        app.stream("orchestration.subscribeCommandOutput", output);
        let item = turn_item::GetTurnItem {
            store: app.needs::<Store>(),
            output: Arc::clone(&hub),
        };
        // `talia-peers` answers the same for a linked environment.
        let item = Arc::new(item);
        app.provides(Arc::clone(&item));
        app.unary("orchestration.getTurnItem", move |request: RpcRequest| {
            let item = Arc::clone(&item);
            async move { item.call(request).await }
        });
        let (store, sink) = (app.needs::<Store>(), app.needs::<dyn EventSink>());
        app.provides(Arc::new(shared::SharedThreads {
            store,
            sink,
            output: Arc::clone(&hub),
        }));
        http::register(app, hub);
        let config = FixedConfig::flags(&[
            "threadResumeCompletionMarker",
            "threadSnapshotPagination",
            "commandOutputStreaming",
        ]);
        app.slot::<ConfigParts>().0.push(Arc::new(config));
    }
}
