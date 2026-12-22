//! What answers a request before, while and after the features run. The
//! listener is there from the start, as upstream's is, so that a client that
//! connects during a long migration learns what it waits for.

use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::handler::Handler;
use axum::http::{HeaderValue, StatusCode, Version, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, any_service};
use serde::Serialize;
use talia_app::{App, PublicHost};
use talia_auth::SessionCheck;
use talia_prims::Clock;
use talia_store::MigrationProgress;
use tokio::sync::watch;

use crate::{deadline, tunnel};

#[derive(Clone)]
pub enum Stage {
    /// The database is being opened. A request is told to come back.
    Opening(Option<Migration>),
    /// The start hooks run. A request waits, as in upstream's
    /// `layerCommandReadiness`, so no command arrives before the last
    /// process's work is repaired.
    Starting,
    Ready(Box<MethodRouter>),
    Stopping,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Migration {
    current: usize,
    total: usize,
    long: bool,
}

impl From<MigrationProgress> for Migration {
    fn from(progress: MigrationProgress) -> Self {
        Self {
            current: progress.current,
            total: progress.total,
            long: progress.long,
        }
    }
}

/// `ServerStartupStatus`.
#[derive(Serialize)]
struct StartupStatus {
    status: &'static str,
    migration: Option<Migration>,
}

#[derive(Clone)]
struct Front {
    stage: watch::Receiver<Stage>,
    /// Times the bodies of requests.
    clock: Arc<dyn Clock>,
}

pub fn service(stage: watch::Receiver<Stage>, clock: Arc<dyn Clock>) -> Router {
    let front = Front { stage, clock };
    Router::new().fallback(answer).with_state(front)
}

/// As Node's server, which keeps an idle connection for upstream's 95 seconds.
/// Ours stays open longer, so a client that trusts this never writes into a
/// closed one.
async fn answer(State(front): State<Front>, request: Request) -> Response {
    let closes = request.version() != Version::HTTP_11
        || request
            .headers()
            .get(header::CONNECTION)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.eq_ignore_ascii_case("close"));
    let mut response = answer_now(front, request).await;
    let headers = response.headers_mut();
    if !closes && !headers.contains_key(header::CONNECTION) {
        headers.insert(header::CONNECTION, HeaderValue::from_static("keep-alive"));
        headers.insert("keep-alive", HeaderValue::from_static("timeout=95"));
    }
    response
}

async fn answer_now(front: Front, request: Request) -> Response {
    let Front { mut stage, clock } = front;
    loop {
        let now = stage.borrow_and_update().clone();
        match now {
            Stage::Opening(migration) => return unavailable(&request, migration),
            Stage::Stopping => return unavailable(&request, None),
            Stage::Ready(app) => {
                return deadline::within(&*clock, request, |request| app.call(request, ())).await;
            }
            Stage::Starting => {
                if stage.changed().await.is_err() {
                    return unavailable(&request, None);
                }
            }
        }
    }
}

/// Upstream's `rejectRequestsUntilServing`.
fn unavailable(request: &Request, migration: Option<Migration>) -> Response {
    let headers = [
        (header::RETRY_AFTER, "1"),
        (header::CONNECTION, "close"),
        (header::CACHE_CONTROL, "no-store"),
    ];
    if request.headers().contains_key(header::UPGRADE) {
        return (StatusCode::SERVICE_UNAVAILABLE, headers).into_response();
    }
    let html = request
        .headers()
        .get(header::ACCEPT)
        .and_then(|accept| accept.to_str().ok())
        .is_some_and(|accept| accept.contains("text/html"));
    let (kind, body) = if html {
        ("text/html; charset=utf-8", page(migration))
    } else {
        let status = StartupStatus {
            status: "starting",
            migration,
        };
        let body = talia_json::to_string(&status).unwrap_or_default();
        ("application/json; charset=utf-8", body)
    };
    let safety = [
        (header::CONTENT_TYPE, kind),
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'",
        ),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ];
    (StatusCode::SERVICE_UNAVAILABLE, headers, safety, body).into_response()
}

fn page(migration: Option<Migration>) -> String {
    let content = match migration {
        Some(Migration { current, total, .. }) => {
            format!("<h1>Finishing update</h1><p>Step {current} of {total}</p>")
        }
        None => "<h1>Starting talia…</h1><p>The app opens when startup finishes.</p>".to_owned(),
    };
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\" />\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\" />\
         <meta http-equiv=\"refresh\" content=\"1\" /><title>Starting talia</title>\
         <style>:root{{color-scheme:light dark}}body{{margin:0;min-height:100vh;display:grid;\
         place-content:center;text-align:center;font:15px system-ui}}h1{{font-size:17px;\
         font-weight:500}}</style></head><body>{content}</body></html>"
    )
}

/// The features' routes and the socket.
pub fn routes(
    app: &mut App,
    socket: MethodRouter,
    sessions: &Arc<dyn SessionCheck>,
    public: Arc<dyn PublicHost>,
) -> MethodRouter {
    let mut router = Router::new().route("/ws", socket);
    for route in std::mem::take(&mut app.http) {
        let path = route.path.clone();
        router = router.route(&path, tunnel::guarded(route, sessions));
    }
    // Upstream's router knows no 405. Its CORS answers `OPTIONS` before that.
    // The fallback, the web feature's, has CORS and compression itself.
    router = router
        .method_not_allowed_fallback(|| async { StatusCode::NOT_FOUND })
        .layer(axum::middleware::from_fn(talia_web::around_routes));
    if let Some(fallback) = app.fallback.take() {
        router = router.fallback_service(fallback);
    }
    any_service(tunnel::told_apart(router, public))
}

/// The address a client on this machine uses, for a listener on `host`.
pub fn origin(host: Option<&str>, port: u16) -> String {
    match host {
        Some(host) if !crate::options::is_wildcard(host) => {
            if host.contains(':') {
                format!("http://[{host}]:{port}")
            } else {
                format!("http://{host}:{port}")
            }
        }
        _ => format!("http://127.0.0.1:{port}"),
    }
}

/// Where the listener's stage is changed.
pub type StageSender = Arc<watch::Sender<Stage>>;

#[cfg(test)]
mod tests {
    use axum::body::{Body, to_bytes};

    use super::*;

    async fn ask(stage: &watch::Receiver<Stage>, name: &str, value: &str) -> (Response, String) {
        let request = Request::builder()
            .header(name, value)
            .body(Body::empty())
            .unwrap();
        let front = Front {
            stage: stage.clone(),
            clock: Arc::new(talia_prims::ManualClock::at(0)),
        };
        let mut response = answer(State(front), request).await;
        let body = std::mem::take(response.body_mut());
        let body = to_bytes(body, usize::MAX).await.unwrap();
        (response, String::from_utf8(body.to_vec()).unwrap())
    }

    #[tokio::test]
    async fn a_client_is_told_what_it_waits_for() {
        let migration = Migration {
            current: 3,
            total: 9,
            long: true,
        };
        let (sender, stage) = watch::channel(Stage::Opening(Some(migration)));
        let (response, body) = ask(&stage, "accept", "*/*").await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            response.headers().get(header::RETRY_AFTER),
            Some(&HeaderValue::from_static("1"))
        );
        assert_eq!(
            body,
            r#"{"status":"starting","migration":{"current":3,"total":9,"long":true}}"#
        );
        let (_, page) = ask(&stage, "accept", "text/html,*/*").await;
        assert!(page.contains("Step 3 of 9"));
        let (_, body) = ask(&stage, "upgrade", "websocket").await;
        assert_eq!(body, "");

        // From here on it waits for the start to finish.
        sender.send_replace(Stage::Starting);
        let waiting = tokio::spawn({
            let stage = stage.clone();
            async move { ask(&stage, "accept", "*/*").await }
        });
        tokio::task::yield_now().await;
        assert!(!waiting.is_finished());
        let app = Router::new().fallback(|| async { "served" });
        sender.send_replace(Stage::Ready(Box::new(any_service(app))));
        assert_eq!(waiting.await.unwrap().1, "served");
    }

    #[test]
    fn origins() {
        assert_eq!(origin(None, 1), "http://127.0.0.1:1");
        assert_eq!(origin(Some("0.0.0.0"), 1), "http://127.0.0.1:1");
        assert_eq!(origin(Some("::1"), 1), "http://[::1]:1");
        assert_eq!(origin(Some("10.0.0.2"), 1), "http://10.0.0.2:1");
    }
}
