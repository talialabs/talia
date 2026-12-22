//! The server `tests/interop/run-live.sh` points upstream's client code at.
//!
//! `/ws` serves the toy methods. `/session/ws` serves a few of upstream's own
//! methods with toy results, for upstream's `RpcSession`; its config snapshot
//! is read from the file named by the first argument.
//!
//! Prints its port, and stops when its input closes.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::response::Response;
use axum::routing::get;
use futures_util::stream::{self, StreamExt};
use serde_json::{Value, json};
use talia_prims::{Clock, SystemClock};
use talia_rpc::{Chunk, ConnectionContext, Failure, Router, RpcUpgrade, close_code};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[path = "../tests/it/toy.rs"]
mod toy;

/// What the client asks about to see its streams being pulled and dropped.
#[derive(Default)]
struct Stats {
    produced: AtomicUsize,
    live: AtomicUsize,
}

/// Held by a stream for as long as it exists.
struct Live(Arc<Stats>);

impl Live {
    fn new(stats: &Arc<Stats>) -> Self {
        stats.live.fetch_add(1, Ordering::SeqCst);
        Self(Arc::clone(stats))
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.0.live.fetch_sub(1, Ordering::SeqCst);
    }
}

fn toy_methods() -> Router {
    let mut router = toy::router();
    let stats = Arc::new(Stats::default());
    let counted = Arc::clone(&stats);
    router.stream("test.produce", move |payload: Value, _| {
        let live = Live::new(&counted);
        live.0.produced.store(0, Ordering::SeqCst);
        async move {
            let count = payload["count"].as_u64().unwrap_or(0);
            Ok(stream::iter(0..count).map(move |index| {
                live.0.produced.fetch_add(1, Ordering::SeqCst);
                Ok::<_, Failure>(Chunk::from(json!(index)))
            }))
        }
    });
    router.unary("test.stats", move |_, _| {
        let produced = stats.produced.load(Ordering::SeqCst);
        let live = stats.live.load(Ordering::SeqCst);
        async move { Ok(json!({ "produced": produced, "live": live })) }
    });
    router
}

/// The methods `session-client.mjs` calls. Its constants match these.
fn session_methods(config_file: PathBuf) -> Router {
    const CONFIG_SNAPSHOTS: usize = 40;
    const STREAM_LENGTH: u64 = 300;
    let mut router = Router::new();
    router.stream("subscribeServerConfig", move |payload: Value, request| {
        let config_file = config_file.clone();
        let ack_window = request.header("x-ack-window");
        async move {
            let error = |error: std::io::Error| Failure::error(error.to_string());
            let text = tokio::fs::read_to_string(&config_file)
                .await
                .map_err(error)?;
            let mut config = talia_json::parse(&text)
                .map_err(|error| Failure::error(error.message().to_owned()))?;
            if let Some(window) = ack_window.and_then(|window| window.parse::<u64>().ok()) {
                config["environment"]["capabilities"]["wsAckWindow"] = json!(window);
            }
            let snapshot = json!({ "version": 1, "type": "snapshot", "config": config });
            // `hostPressure` marks the script's second subscription, which
            // gets a run of snapshots and an end.
            let snapshots = if payload["hostPressure"] == json!(true) {
                stream::iter(vec![snapshot; CONFIG_SNAPSHOTS]).boxed()
            } else {
                stream::iter([snapshot]).chain(stream::pending()).boxed()
            };
            Ok(snapshots.map(|item| Ok::<_, Failure>(Chunk::from(item))))
        }
    });
    router.unary("server.probe", |_, _| async {
        Ok(json!({ "serverTime": "2026-01-02T03:04:05.000Z" }))
    });
    router.unary("server.getConfig", |_, _| async {
        Err(Failure::Fail(json!({
            "_tag": "EnvironmentAuthorizationError",
            "message": "The authenticated token is missing required scope: orchestration:operate.",
            "requiredScope": "orchestration:operate",
            "requiredPermission": "orchestration:operate",
        })))
    });
    router.unary("server.getSettings", |_, _| async {
        Err(Failure::error("the settings are on fire"))
    });
    // `server.refreshProviders` is left out: the method the server lacks.
    router.stream(
        "pullRequests.subscribeLinkedThreadRefreshes",
        |_, _| async {
            Ok(stream::iter(0..STREAM_LENGTH)
                .map(|index| Ok::<_, Failure>(Chunk::from(json!(index)))))
        },
    );
    router.stream("subscribeHtmlPreviewTheme", |_, _| async {
        Ok(stream::repeat(json!(true)).map(|item| Ok::<_, Failure>(Chunk::from(item))))
    });
    router.stream("terminal.attach", |_, _| async {
        let event = |kind: &str, data: Option<String>| {
            let mut event =
                json!({ "type": kind, "threadId": "thread-1", "terminalId": "default" });
            if let Some(data) = data {
                event["data"] = data.into();
            }
            Ok::<_, Failure>(Chunk::from(event))
        };
        let mut events: Vec<_> = (0..3)
            .map(|line| event("output", Some(format!("line {line}\r\n"))))
            .collect();
        events.push(event("output", Some("aé€😀".repeat(12_500))));
        events.push(event("closed", None));
        Ok(stream::iter(events))
    });
    router
}

fn route(methods: Router, clock: Arc<dyn Clock>) -> axum::routing::MethodRouter {
    let methods = Arc::new(methods);
    get(move |upgrade: RpcUpgrade| async move {
        let response: Response = upgrade.on_upgrade(move |socket| async move {
            let revoke = toy::Revoke::default();
            let context = ConnectionContext::new().with(revoke.clone());
            let close = async move {
                revoke.0.notified().await;
                close_code::NORMAL
            };
            socket.serve(methods, context, clock, close).await;
        });
        response
    })
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let config_file = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .ok_or_else(|| anyhow::anyhow!("usage: interop_server <server-config.json>"))?;
    let clock: Arc<dyn Clock> = Arc::new(SystemClock::new());
    let app = axum::Router::new()
        .route("/ws", route(toy_methods(), Arc::clone(&clock)))
        .route("/session/ws", route(session_methods(config_file), clock));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let mut out = tokio::io::stdout();
    out.write_all(format!("{port}\n").as_bytes()).await?;
    out.flush().await?;

    let input_closed = async {
        let mut sink = Vec::new();
        let _ = tokio::io::stdin().read_to_end(&mut sink).await;
    };
    tokio::select! {
        served = axum::serve(listener, app) => served?,
        () = input_closed => {}
    }
    Ok(())
}
