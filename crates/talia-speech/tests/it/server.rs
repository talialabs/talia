//! A server with the settings and speech features, and who may call it.

use std::collections::BTreeSet;
use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::Poll;

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::http::request::Parts;
use axum::http::{Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::Value;
use talia_app::{
    ClientSession, Environment, Feature, HookError, Registry, RpcError, ServerOptions, assemble,
};
use talia_auth::{Connection, SessionCheck, TicketUse};
use talia_kernel::Env;
use talia_settings::Settings;
use talia_speech::SpeechFeature;
use tokio_util::sync::CancellationToken;
use tower_service::Service as _;

/// `Bearer full` may do all a paired client may, `Bearer read` only read and
/// `Bearer operate` only operate.
struct Sessions;

fn session(parts: &Parts) -> Result<ClientSession, Response> {
    let token = parts.headers.get(header::AUTHORIZATION);
    let scopes: &[&str] = match token.and_then(|value| value.to_str().ok()) {
        Some("Bearer full") => &[
            "orchestration:read",
            "orchestration:operate",
            "settings:write",
            "providers:manage",
            "filesystem:read",
        ],
        Some("Bearer read") => &["orchestration:read"],
        Some("Bearer operate") => &["orchestration:operate"],
        _ => return Err(StatusCode::UNAUTHORIZED.into_response()),
    };
    Ok(ClientSession {
        session_id: "session".to_owned(),
        client_id: String::new(),
        scopes: scopes
            .iter()
            .map(|scope| (*scope).to_owned())
            .collect::<BTreeSet<_>>(),
        query: Default::default(),
    })
}

#[async_trait]
impl SessionCheck for Sessions {
    async fn authenticate(&self, parts: &Parts) -> Result<ClientSession, Response> {
        session(parts)
    }

    async fn authenticate_for(
        &self,
        parts: &Parts,
        scope: talia_contracts::AuthEnvironmentScope,
    ) -> Result<ClientSession, Response> {
        let session = self.authenticate(parts).await?;
        if session.has_scope(scope.as_str()) {
            Ok(session)
        } else {
            Err(StatusCode::FORBIDDEN.into_response())
        }
    }

    async fn authenticate_upgrade(
        &self,
        parts: &Parts,
        _: TicketUse,
    ) -> Result<ClientSession, Response> {
        session(parts)
    }

    fn authorize(&self, _: &ClientSession, _: &str, _: &Value) -> Result<(), RpcError> {
        Ok(())
    }

    async fn connected(&self, _: &ClientSession) -> Connection {
        Connection::new(CancellationToken::new(), ())
    }
}

/// The environment's name, as the recording has it.
struct Label;

#[async_trait]
impl Environment for Label {
    async fn descriptor(&self) -> Result<Value, HookError> {
        Ok(serde_json::json!({ "label": "label" }))
    }
}

struct Host {
    options: Arc<ServerOptions>,
    env: Arc<Env>,
}

impl Feature for Host {
    fn name(&self) -> &'static str {
        "host"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<dyn SessionCheck>(Arc::new(Sessions));
        app.provides::<Env>(Arc::clone(&self.env));
        app.provides::<ServerOptions>(Arc::clone(&self.options));
        app.provides::<dyn Environment>(Arc::new(Label));
    }
}

pub struct Server {
    router: Router,
    pub home: tempfile::TempDir,
}

impl Server {
    pub fn new() -> anyhow::Result<Self> {
        Self::with_providers(None)
    }

    /// A server whose providers are at `providers`. It answers as where a
    /// speech engine runs, as upstream's did when it was recorded.
    pub fn with_providers(providers: Option<String>) -> anyhow::Result<Self> {
        let speech = match providers {
            Some(origin) => SpeechFeature::with_providers_at(origin),
            None => SpeechFeature::default(),
        };
        Self::of(speech.with_engine(), talia_kernel::testing::env())
    }

    /// A server with this `speech` feature, on this clock.
    pub fn of(speech: SpeechFeature, env: Env) -> anyhow::Result<Self> {
        Self::beside(speech, env, &[])
    }

    /// The same, with `others` in the server too.
    pub fn beside(
        speech: SpeechFeature,
        env: Env,
        others: &[&dyn Feature],
    ) -> anyhow::Result<Self> {
        let home = tempfile::tempdir()?;
        let base = home.path().to_path_buf();
        let state = base.join("userdata");
        std::fs::create_dir_all(&state)?;
        let host = Host {
            options: Arc::new(ServerOptions {
                host: None,
                port: 0,
                base_dir: base.clone(),
                state_dir: state,
                cwd: base,
                static_dir: None,
                no_browser: true,
                auto_bootstrap_project_from_cwd: false,
            }),
            env: Arc::new(env),
        };
        let mut features: Vec<&dyn Feature> = vec![&host, &Settings, &speech];
        features.extend_from_slice(others);
        let app = assemble(&features).map_err(|problems| anyhow::anyhow!("{problems:?}"))?;
        let mut router = Router::new();
        for route in app.http {
            router = router.route(&route.path, route.handler);
        }
        Ok(Self { router, home })
    }

    pub fn router(&self) -> Router {
        self.router.clone()
    }

    /// The status, content type and body a request is answered with.
    pub async fn call(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Option<(&str, Vec<u8>)>,
    ) -> anyhow::Result<(u16, String, Vec<u8>)> {
        let mut request = Request::builder().method(method).uri(path);
        if let Some(token) = token {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let body = match body {
            Some((kind, bytes)) => {
                request = request.header(header::CONTENT_TYPE, kind);
                Body::from(bytes)
            }
            None => Body::empty(),
        };
        let response = self.router().call(request.body(body)?).await?;
        read(response).await
    }

    /// What the audio element gets: the address alone, with no session.
    pub async fn audio(&self, path: &str) -> anyhow::Result<(u16, String, String, Vec<u8>)> {
        let request = Request::builder().uri(path).body(Body::empty())?;
        let response = self.router().call(request).await?;
        let cache = response.headers().get(header::CACHE_CONTROL);
        let cache = cache.map(|cache| cache.to_str().map(str::to_owned));
        let cache = cache.transpose()?.unwrap_or_default();
        let (status, kind, body) = read(response).await?;
        Ok((status, kind, cache, body))
    }
}

async fn read(response: Response) -> anyhow::Result<(u16, String, Vec<u8>)> {
    let status = response.status().as_u16();
    let kind = response.headers().get(header::CONTENT_TYPE);
    let kind = kind.map(|kind| kind.to_str().map(str::to_owned));
    let body = axum::body::to_bytes(response.into_body(), usize::MAX).await?;
    Ok((status, kind.transpose()?.unwrap_or_default(), body.to_vec()))
}

/// Upstream's middleware reads the announced length first (`http.ts`).
#[tokio::test]
async fn refuses_a_recording_by_its_announced_length_without_reading_it() -> anyhow::Result<()> {
    let server = Server::new()?;
    for path in [
        "/api/voice/transcribe",
        "/api/voice/cloud/openai/transcribe",
    ] {
        let read = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&read);
        let body = futures_util::stream::poll_fn(move |_| {
            seen.store(true, Ordering::SeqCst);
            Poll::Ready(None::<Result<Vec<u8>, Infallible>>)
        });
        let request = Request::post(path)
            .header(header::AUTHORIZATION, "Bearer full")
            .header(header::CONTENT_LENGTH, "2000000000")
            .body(Body::from_stream(body))?;
        let response = server.router().call(request).await?;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{path}");
        assert!(!read.load(Ordering::SeqCst), "{path}");
    }
    Ok(())
}
