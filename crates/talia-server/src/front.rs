//! What answers a request before, while and after the features run. The
//! listener is there from the start, as upstream's is, so that a client that
//! connects during a long migration learns what it waits for.

use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::handler::Handler;
use axum::http::{HeaderValue, StatusCode, Version, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, any_service};
use serde::Serialize;
use talia_app::{App, BodyDeadline, PublicHost};
use talia_auth::SessionCheck;
use talia_store::MigrationProgress;
use tokio::sync::watch;

use crate::deadline::{self, Bodies};
use crate::{home, tunnel};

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
#[cfg_attr(test, derive(serde::Deserialize))]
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
    bodies: Bodies,
}

pub(crate) fn service(stage: watch::Receiver<Stage>, bodies: Bodies) -> Router {
    let front = Front { stage, bodies };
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
    let Front { mut stage, bodies } = front;
    loop {
        let now = stage.borrow_and_update().clone();
        match now {
            Stage::Opening(migration) => return unavailable(&request, migration),
            Stage::Stopping => return unavailable(&request, None),
            Stage::Ready(app) => {
                return deadline::within(&bodies, request, |request| app.call(request, ())).await;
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

/// Upstream's `startup.raw.html`, with our name in the title.
const STARTUP_PAGE: &str = include_str!("startup.html");

/// The hint always takes its space, so a long step does not shift the centered
/// page.
const LONG_MIGRATION_HINT: &str =
    "This step can take a while with a lot of chat history. talia opens when it's done.";

/// Upstream's `startupPage`.
fn page(migration: Option<Migration>) -> String {
    let content = match migration {
        Some(Migration {
            current,
            total,
            long,
        }) => {
            // Prints as JavaScript does: these are all between 0 and 100.
            let done = (current as f64 - 1.0) / total as f64 * 100.0;
            let off = if long { "" } else { " off" };
            format!(
                "<h1>Finishing update</h1><div class=\"track\"><div style=\"width:{done}%\">\
                 </div></div><p>Step {current} of {total}</p>\
                 <p class=\"hint{off}\">{LONG_MIGRATION_HINT}</p>"
            )
        }
        None => "<h1>Starting talia…</h1><p>The app opens when startup finishes.</p>".to_owned(),
    };
    STARTUP_PAGE.replace("__content__", &content)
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
    let router = router.layer(from_fn_with_state(Arc::clone(sessions), who_asks));
    let router = home::guarded(router, sessions);
    any_service(tunnel::told_apart(router, public))
}

/// While strangers hold all their connections, only somebody who is known is
/// answered on one more. The web app's own files ask nobody who they are, so
/// that is asked here: a page that is signed in still loads.
async fn who_asks(
    State(sessions): State<Arc<dyn SessionCheck>>,
    request: Request,
    next: Next,
) -> Response {
    let asked = request.extensions().get::<BodyDeadline>();
    if !asked.is_some_and(BodyDeadline::crowded) {
        return next.run(request).await;
    }
    let (mut parts, body) = request.into_parts();
    // The route asks again, and a bound token's proof counts once.
    talia_auth::checked_twice(&mut parts.extensions);
    // It vouches for a good one. The route says what it has to say to another.
    let _ = sessions.authenticate(&parts).await;
    next.run(Request::from_parts(parts, body)).await
}

/// Upstream's request logger (`HttpMiddleware.logger`), which
/// `--log-websocket-events` turns on: a line for each request, without its
/// query.
pub fn logged(app: MethodRouter) -> MethodRouter {
    app.layer(axum::middleware::from_fn(
        async |request: Request, next: axum::middleware::Next| {
            let method = request.method().clone();
            let path = logged_path(request.uri().path());
            let response = next.run(request).await;
            tracing::info!(
                http.method = %method,
                http.url = %path,
                http.status = response.status().as_u16(),
                "Sent HTTP response"
            );
            response
        },
    ))
}

/// A path as the log may have it: what lets its reader in is left out, by the
/// routes that carry such a thing (upstream redacts the same: a webhook's
/// `token`, and all of a signed address), and any other long part besides.
fn logged_path(path: &str) -> String {
    const LEFT_OUT: &str = "<redacted>";
    for signed in ["/api/assets/", "/api/attachments/upload/"] {
        if path
            .strip_prefix(signed)
            .is_some_and(|rest| !rest.is_empty())
        {
            return format!("{signed}{LEFT_OUT}");
        }
    }
    let hook = path.strip_prefix("/api/hooks/");
    if let Some((id, _token)) = hook.and_then(|rest| rest.split_once('/')) {
        return logged_path(&format!("/api/hooks/{id}")) + "/" + LEFT_OUT;
    }
    let parts: Vec<&str> = path
        .split('/')
        .map(|part| if part.len() > 48 { LEFT_OUT } else { part })
        .collect();
    parts.join("/")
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
    use std::net::SocketAddr;
    use std::time::Duration;

    use axum::body::{Body, to_bytes};
    use axum::extract::ConnectInfo;
    use serde_json::json;
    use talia_app::{Feature, Registry, RpcRequest, ServerOptions};
    use talia_kernel::Env;
    use talia_prims::{ManualClock, SeededRandom, Uuids};
    use talia_web::{HostFacts, WebFeature};
    use tokio::sync::mpsc;
    use tokio::task::JoinHandle;

    use super::*;

    #[test]
    fn what_lets_one_in_is_not_logged() {
        let task = "t".repeat(43);
        let workflow = "0b7e6a52-3c1f-4d8a-9a61-5f2f6c1d9e40";
        for token in [task.as_str(), workflow] {
            assert_eq!(
                logged_path(&format!("/api/hooks/hook-1/{token}")),
                "/api/hooks/hook-1/<redacted>"
            );
            assert_eq!(
                logged_path(&format!("/api/hooks/hook-1/{token}/more")),
                "/api/hooks/hook-1/<redacted>"
            );
        }
        assert_eq!(
            logged_path("/api/assets/signed/notes.md"),
            "/api/assets/<redacted>"
        );
        assert_eq!(
            logged_path("/api/attachments/upload/signed"),
            "/api/attachments/upload/<redacted>"
        );
        // Any other long part, whatever route it is on.
        let long = "a".repeat(49);
        assert_eq!(
            logged_path(&format!("/other/{long}/x")),
            "/other/<redacted>/x"
        );
        assert_eq!(logged_path("/"), "/");
    }

    async fn ask(stage: &watch::Receiver<Stage>, name: &str, value: &str) -> (Response, String) {
        let request = Request::builder()
            .header(name, value)
            .body(Body::empty())
            .unwrap();
        let front = Front {
            stage: stage.clone(),
            bodies: Bodies::new(Arc::new(ManualClock::at(0)), 1),
        };
        let mut response = answer(State(front), request).await;
        let body = std::mem::take(response.body_mut());
        let body = to_bytes(body, usize::MAX).await.unwrap();
        (response, String::from_utf8(body.to_vec()).unwrap())
    }

    struct Base(ServerOptions, ManualClock);

    impl Feature for Base {
        fn name(&self) -> &'static str {
            "test base"
        }
        fn register(&self, app: &mut Registry) {
            app.provides(Arc::new(self.0.clone()));
            let clock = Arc::new(self.1.clone());
            let uuids = Uuids::new(Arc::new(SeededRandom::from_text("front")), clock.clone());
            app.provides(Arc::new(Env {
                clock,
                uuids: Arc::new(uuids),
            }));
        }
    }

    /// An upload of `size` bytes through the front to the real upload route,
    /// its body sent through the channel as the test chooses.
    async fn upload(
        app: &App,
        front: Front,
        size: usize,
    ) -> (mpsc::Sender<Vec<u8>>, JoinHandle<StatusCode>) {
        let input = json!({ "type": "file", "name": "big.zip", "mimeType": "application/zip",
            "sizeBytes": size });
        let request = RpcRequest::local("attachments.createUploadUrl", input);
        let issued = app.rpc.call(request).await.expect("a URL");
        let (sender, chunks) = mpsc::channel(1);
        let body = futures_util::stream::unfold(chunks, |mut chunks| async {
            let chunk: Vec<u8> = chunks.recv().await?;
            Some((Ok::<_, std::io::Error>(chunk), chunks))
        });
        let mut request = Request::post(issued["relativeUrl"].as_str().expect("a path"))
            .header(header::CONTENT_LENGTH, size)
            .body(Body::from_stream(body))
            .unwrap();
        let peer = SocketAddr::from(([127, 0, 0, 1], 50_000));
        request.extensions_mut().insert(ConnectInfo(peer));
        let asked = tokio::spawn(async move { answer(State(front), request).await.status() });
        (sender, asked)
    }

    /// The server's limit on a body is upstream's, and so is what it leaves
    /// out: a large upload that was taken.
    #[tokio::test]
    async fn only_a_large_upload_may_take_longer_than_a_body_has() {
        let home = tempfile::tempdir().unwrap();
        let clock = ManualClock::at(0);
        let options = ServerOptions {
            host: Some("127.0.0.1".to_owned()),
            port: 0,
            base_dir: home.path().to_owned(),
            state_dir: home.path().join("userdata"),
            cwd: home.path().join("project"),
            static_dir: None,
            no_browser: true,
            auto_bootstrap_project_from_cwd: false,
        };
        let random = Arc::new(SeededRandom::from_text("key"));
        let web = WebFeature::with(random, HostFacts::default());
        let base = Base(options, clock.clone());
        let app = talia_app::assemble(&[&base, &web]).expect("the features fit");
        let ready = Stage::Ready(Box::new(app.fallback.clone().expect("a fallback")));
        let (_stages, stage) = watch::channel(ready);
        let front = Front {
            stage,
            bodies: Bodies::new(Arc::new(clock.clone()), 1),
        };

        const CHUNK: usize = 9 * 1024 * 1024;
        let (body, asked) = upload(&app, front.clone(), 6 * CHUNK).await;
        for sent in 0..6 {
            // Twenty minutes in all, never five with nothing.
            if sent > 0 {
                clock.advance(Duration::from_secs(4 * 60)).await;
            }
            body.send(vec![1; CHUNK]).await.expect("still read");
        }
        drop(body);
        assert_eq!(asked.await.expect("an answer"), StatusCode::NO_CONTENT);

        let sleeping = clock.sleepers();
        let (body, asked) = upload(&app, front, 1000).await;
        body.send(vec![1; 500]).await.expect("read");
        while clock.sleepers() == sleeping {
            tokio::task::yield_now().await;
        }
        clock.advance(Duration::from_secs(299)).await;
        assert!(!asked.is_finished());
        clock.advance(Duration::from_secs(1)).await;
        assert_eq!(asked.await.expect("an answer"), StatusCode::REQUEST_TIMEOUT);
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

    #[derive(serde::Deserialize)]
    struct Recorded {
        migration: Option<Migration>,
        page: String,
    }

    #[test]
    fn the_start_page_is_upstreams() {
        let recorded = include_str!("../tests/upstream/page.expected.json");
        let recorded: Vec<Recorded> = serde_json::from_str(recorded).unwrap();
        assert!(recorded.len() > 1);
        for theirs in recorded {
            assert_eq!(
                page(theirs.migration),
                theirs.page.replace("T3 Code", "talia")
            );
        }
    }

    #[test]
    fn origins() {
        assert_eq!(origin(None, 1), "http://127.0.0.1:1");
        assert_eq!(origin(Some("0.0.0.0"), 1), "http://127.0.0.1:1");
        assert_eq!(origin(Some("::1"), 1), "http://[::1]:1");
        assert_eq!(origin(Some("10.0.0.2"), 1), "http://10.0.0.2:1");
    }
}
