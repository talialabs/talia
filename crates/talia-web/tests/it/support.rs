//! A server of one feature, and a client that shows every header.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use axum::Router;
use axum::body::Bytes;
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse as _, Response};
use http_body_util::{BodyExt as _, Full};
use hyper::Request;
use hyper_util::rt::TokioIo;
use serde_json::Value;
use talia_app::{App, ClientSession, DevWeb, Feature, Registry, RpcError, ServerOptions};
use talia_auth::{Connection, SessionCheck, TicketUse};
use talia_kernel::Env;
use talia_prims::{ManualClock, SeededRandom, Uuids};
use talia_web::{HostFacts, WebFeature};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

/// The moment every test starts at.
pub const NOW: i64 = 1_800_000_000_000;

struct Base {
    options: ServerOptions,
    clock: ManualClock,
    dev: Option<DevWeb>,
}

impl Feature for Base {
    fn name(&self) -> &'static str {
        "test base"
    }
    fn register(&self, app: &mut Registry) {
        app.provides(Arc::new(self.options.clone()));
        if let Some(dev) = &self.dev {
            app.provides(Arc::new(dev.clone()));
        }
        let clock = Arc::new(self.clock.clone());
        let uuids = Uuids::new(Arc::new(SeededRandom::from_text("web")), clock.clone());
        app.provides(Arc::new(Env {
            clock,
            uuids: Arc::new(uuids),
        }));
        app.provides::<dyn SessionCheck>(Arc::new(Cookies));
    }
}

/// Signs in whoever sends a session cookie or says what they may do.
struct Cookies;

#[async_trait]
impl SessionCheck for Cookies {
    async fn authenticate(&self, parts: &Parts) -> Result<ClientSession, Response> {
        let header = |name: &str| parts.headers.get(name)?.to_str().ok().map(str::to_owned);
        let may: &[&str] = match header("authorization").as_deref() {
            Some("Bearer reader") => &["orchestration:read"],
            Some("Bearer operator") => &["orchestration:operate"],
            None if header("cookie").is_some() => &["orchestration:operate"],
            _ => return Err(StatusCode::UNAUTHORIZED.into_response()),
        };
        Ok(ClientSession {
            session_id: "session".to_owned(),
            client_id: "client".to_owned(),
            scopes: may.iter().map(|&scope| scope.to_owned()).collect(),
            query: BTreeMap::new(),
        })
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
        self.authenticate(parts).await
    }

    fn authorize(&self, _: &ClientSession, _: &str, _: &Value) -> Result<(), RpcError> {
        Ok(())
    }

    async fn connected(&self, _: &ClientSession) -> Connection {
        Connection::new(CancellationToken::new(), ())
    }
}

pub struct Server {
    pub app: App,
    pub clock: ManualClock,
    pub state_dir: PathBuf,
    pub address: SocketAddr,
    serving: tokio::task::JoinHandle<()>,
    _home: Option<tempfile::TempDir>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.serving.abort();
    }
}

pub fn facts() -> HostFacts {
    HostFacts {
        os: "linux".to_owned(),
        arch: "x86_64".to_owned(),
        hostname: "test-host".to_owned(),
        chassis_type: "23".to_owned(),
        ..HostFacts::default()
    }
}

impl Server {
    pub async fn start(static_dir: Option<PathBuf>) -> Self {
        Self::start_with(static_dir, &[]).await
    }

    /// With `others` beside the web feature.
    pub async fn start_with(static_dir: Option<PathBuf>, others: &[&dyn Feature]) -> Self {
        let home = tempfile::tempdir().expect("a temporary folder");
        let mut server = Self::start_at(home.path(), static_dir, others).await;
        server._home = Some(home);
        server
    }

    /// With its state below `base`, which the caller keeps.
    pub async fn start_at(
        base_dir: &std::path::Path,
        static_dir: Option<PathBuf>,
        others: &[&dyn Feature],
    ) -> Self {
        Self::start_on(base_dir, static_dir, others, None, None).await
    }

    /// As with `--dev-url`.
    pub async fn start_dev(static_dir: Option<PathBuf>, dev: DevWeb) -> Self {
        let home = tempfile::tempdir().expect("a temporary folder");
        let mut server = Self::start_on(home.path(), static_dir, &[], None, Some(dev)).await;
        server._home = Some(home);
        server
    }

    /// On a machine with `free` bytes of disk.
    pub async fn start_with_disk(free: u64) -> Self {
        let home = tempfile::tempdir().expect("a temporary folder");
        let free: talia_web::FreeDisk = Arc::new(move |_| free);
        let mut server = Self::start_on(home.path(), None, &[], Some(free), None).await;
        server._home = Some(home);
        server
    }

    async fn start_on(
        base_dir: &std::path::Path,
        static_dir: Option<PathBuf>,
        others: &[&dyn Feature],
        free_disk: Option<talia_web::FreeDisk>,
        dev: Option<DevWeb>,
    ) -> Self {
        let state_dir = base_dir.join("userdata");
        let clock = ManualClock::at(NOW);
        let base = Base {
            options: ServerOptions {
                host: Some("127.0.0.1".to_owned()),
                port: 0,
                base_dir: base_dir.to_owned(),
                state_dir: state_dir.clone(),
                cwd: base_dir.join("project"),
                static_dir,
                no_browser: true,
                auto_bootstrap_project_from_cwd: false,
            },
            clock: clock.clone(),
            dev,
        };
        let mut web = WebFeature::with(Arc::new(SeededRandom::from_text("key")), facts())
            .document_reader(document_reader());
        if let Some(free) = free_disk {
            web = web.free_disk(free);
        }
        let mut features: Vec<&dyn Feature> = vec![&base, &web];
        features.extend(others);
        let app = talia_app::assemble(&features).expect("the features fit");
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let address = listener.local_addr().expect("an address");
        let mut fallback = app.fallback.clone().expect("the web fallback");
        if let Some(dev) = &base.dev {
            fallback = talia_web::dev_cors(fallback, dev);
        }
        let router = Router::new().fallback_service(fallback);
        let serving = tokio::spawn(async move {
            let router = router.into_make_service_with_connect_info::<SocketAddr>();
            axum::serve(listener, router).await.expect("serving");
        });
        Self {
            app,
            clock,
            state_dir,
            address,
            serving,
            _home: None,
        }
    }

    /// `chunked` sends the body without announcing its length.
    pub async fn send(
        &self,
        method: &str,
        target: &str,
        headers: &[(String, String)],
        body: Vec<u8>,
        chunked: bool,
    ) -> Answer {
        let stream = TcpStream::connect(self.address).await.expect("connected");
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .expect("a connection");
        let connection = tokio::spawn(connection);
        let mut request = Request::builder().method(method).uri(target);
        if !headers.iter().any(|(name, _)| name == "host") {
            request = request.header("host", self.address.to_string());
        }
        for (name, value) in headers {
            if name != "transfer-encoding" {
                request = request.header(name, value);
            }
        }
        let body = Bytes::from(body);
        let body = if chunked {
            let whole = futures_util::stream::iter([Ok::<_, std::convert::Infallible>(
                hyper::body::Frame::data(body),
            )]);
            http_body_util::StreamBody::new(whole).boxed()
        } else {
            Full::new(body).boxed()
        };
        let response = sender
            .send_request(request.body(body).expect("a request"))
            .await
            .expect("an answer");
        let status = response.status().as_u16();
        let mut kept = BTreeMap::new();
        for (name, value) in response.headers() {
            let name = name.as_str();
            if !["date", "connection", "keep-alive", "transfer-encoding"].contains(&name) {
                kept.insert(
                    name.to_owned(),
                    String::from_utf8_lossy(value.as_bytes()).into_owned(),
                );
            }
        }
        let body = response
            .into_body()
            .collect()
            .await
            .expect("a whole body")
            .to_bytes()
            .to_vec();
        connection.abort();
        Answer {
            status,
            headers: kept,
            body,
        }
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub async fn get(&self, target: &str) -> Answer {
        self.send("GET", target, &[], Vec::new(), false).await
    }
}

pub struct Answer {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

impl Answer {
    /// The body as it was before compression.
    pub fn decoded(&self) -> Vec<u8> {
        use std::io::Read as _;
        let mut out = Vec::new();
        let encoding = self.headers.get("content-encoding").map(String::as_str);
        match encoding.filter(|_| !self.body.is_empty()) {
            Some("gzip") => {
                flate2::read::GzDecoder::new(&self.body[..])
                    .read_to_end(&mut out)
                    .expect("gzip");
            }
            Some("deflate") => {
                flate2::read::ZlibDecoder::new(&self.body[..])
                    .read_to_end(&mut out)
                    .expect("deflate");
            }
            Some("br") => {
                brotli::Decompressor::new(&self.body[..], 4096)
                    .read_to_end(&mut out)
                    .expect("brotli");
            }
            Some("zstd") => out = zstd::stream::decode_all(&self.body[..]).expect("zstd"),
            _ => out = self.body.clone(),
        }
        out
    }
}

/// This test program as the reader of documents: a shell starts it on one test,
/// with what that test says on a descriptor of its own.
fn document_reader() -> talia_documents::Reader {
    let script = r#"TALIA_TEST_DOCUMENT="$1" exec "$0" --exact support::a_document_is_read_here \
        --nocapture 3>&1 >/dev/null"#;
    let tests = std::env::current_exe().expect("this program");
    talia_documents::Reader {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into(), tests.into()],
    }
}

/// Not a test: what [`document_reader`] starts.
#[test]
fn a_document_is_read_here() {
    let Ok(extension) = std::env::var("TALIA_TEST_DOCUMENT") else {
        return;
    };
    let output = std::fs::File::options()
        .write(true)
        .open("/dev/fd/3")
        .expect("where the text goes");
    let input = std::io::stdin().lock();
    let keep = std::os::fd::AsRawFd::as_raw_fd(&output);
    std::process::exit(talia_documents::child::read(&extension, input, output, Some(keep)).into());
}
