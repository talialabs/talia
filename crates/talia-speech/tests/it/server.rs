//! A server with the settings and speech features, and who may call it.

use std::collections::BTreeSet;
use std::sync::Arc;

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::http::request::Parts;
use axum::http::{Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::Value;
use talia_app::{ClientSession, Feature, Registry, RpcError, ServerOptions, assemble};
use talia_auth::{Connection, SessionCheck, TicketUse};
use talia_kernel::Env;
use talia_settings::Settings;
use talia_speech::SpeechFeature;
use tokio_util::sync::CancellationToken;
use tower_service::Service as _;

/// `Bearer full` may do all a paired client may, `Bearer read` only read.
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

struct Host {
    options: Arc<ServerOptions>,
}

impl Feature for Host {
    fn name(&self) -> &'static str {
        "host"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<dyn SessionCheck>(Arc::new(Sessions));
        app.provides::<Env>(Arc::new(talia_kernel::testing::env()));
        app.provides::<ServerOptions>(Arc::clone(&self.options));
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

    /// A server whose providers are at `providers`.
    pub fn with_providers(providers: Option<String>) -> anyhow::Result<Self> {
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
        };
        let speech = match providers {
            Some(origin) => SpeechFeature::with_providers_at(origin),
            None => SpeechFeature::default(),
        };
        let app = assemble(&[&host, &Settings, &speech])
            .map_err(|problems| anyhow::anyhow!("{problems:?}"))?;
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
