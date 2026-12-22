//! One thread for a client: `subscribeThread`, its snapshot and then its
//! events, so that the web app can open a thread and watch it live, and the
//! HTTP routes the app reads the same thread from.

mod coalesce;
mod delta;
mod encode;
mod http;
mod input;
mod projection;
mod replay;
mod subscribe;
mod turn_item;

use serde::Serialize;
use talia_app::{ConfigParts, Feature, FixedConfig, Registry};
use talia_kernel::EventSink;
use talia_model::Event;
use talia_store::Store;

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
        let handler = ThreadStream {
            store: app.needs::<Store>(),
            sink: app.needs::<dyn EventSink>(),
        };
        app.stream("orchestration.subscribeThread", handler);
        let projection = projection::GetThreadProjection {
            store: app.needs::<Store>(),
        };
        app.unary("orchestration.getThreadProjection", projection);
        let item = turn_item::GetTurnItem {
            store: app.needs::<Store>(),
        };
        app.unary("orchestration.getTurnItem", item);
        http::register(app);
        let config =
            FixedConfig::flags(&["threadResumeCompletionMarker", "threadSnapshotPagination"]);
        app.slot::<ConfigParts>()
            .0
            .push(std::sync::Arc::new(config));
    }
}
