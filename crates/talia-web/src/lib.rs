//! The HTTP side of the server, apart from the socket and sign-in: the web
//! app's files, the environment descriptor, attachment uploads and the signed
//! asset URLs they are read back through. Uploads become a thread's own here
//! too ([`claims`], [`IntakeFeature`]).
//!
//! Everything is served from the router's fallback, which follows upstream's
//! route table itself, so a method upstream's router would pass to the static
//! files does so here too.

mod app_icons;
mod assets;
pub mod claims;
mod cleanup;
mod compress;
mod copies;
mod dev;
mod environment;
pub mod guests;
mod host_media;
mod images;
mod input;
mod intake;
pub mod mcp_app;
mod mime;
mod packed;
mod pending;
mod persist;
mod reply;
mod room;
mod serve;
mod shrink;
mod signer;
mod static_files;
mod store;
mod traces;
mod upload;
#[cfg(test)]
mod upstream_cases;
mod user_action;

use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use axum::body::{Body, HttpBody as _};
use axum::extract::{ConnectInfo, Request};
use axum::http::{Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;
use serde_json::{Value, json};
use talia_app::{
    ACCOUNT_ONLY, AlwaysOn, BodyDeadline, DevWeb, Environment, EnvironmentCapabilities, Feature,
    Need, Phase, Registry, RpcRequest, ServerOptions, ServerUpdates, ViaHome, Want, route_of,
};
use talia_auth::SessionCheck;
use talia_documents::{DocumentText, Reader};
use talia_kernel::{
    AttachmentTexts, Env, FileAssets, HostMedia, ProjectFavicons, Reads, SettingsReader,
};
use talia_model::ChatAttachment;
use talia_prims::{Random, SystemRandom};
use tokio::sync::OnceCell;

pub use assets::content_disposition;
pub use dev::dev_cors;
pub use environment::{HostFacts, SERVER_VERSION, environment_beside};
pub use intake::IntakeFeature;
pub use room::FreeDisk;
pub use signer::Signer;
pub use traces::BrowserSpans;

use crate::app_icons::{AppIcons, Mac};
use crate::environment::Descriptor;
use crate::packed::Packer;
use crate::reply::Reply;

/// The largest window of unacknowledged stream chunks the socket honours.
const MAX_SOCKET_ACK_WINDOW: u32 = 4;

pub struct WebFeature {
    /// For the key that signs URLs.
    random: Arc<dyn Random>,
    host: Option<HostFacts>,
    free_disk: FreeDisk,
    reader: Reader,
}

impl Default for WebFeature {
    fn default() -> Self {
        Self {
            random: Arc::new(SystemRandom),
            host: None,
            free_disk: room::of_this_machine(),
            reader: Reader::default(),
        }
    }
}

impl WebFeature {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// With made-up chance and machine, for tests.
    #[must_use]
    pub fn with(random: Arc<dyn Random>, host: HostFacts) -> Self {
        Self {
            random,
            host: Some(host),
            free_disk: room::of_this_machine(),
            reader: Reader::default(),
        }
    }

    /// With another program to read attached documents, for tests, which are
    /// no `talia`.
    #[must_use]
    pub fn document_reader(mut self, reader: Reader) -> Self {
        self.reader = reader;
        self
    }

    /// With made-up free disk space, for tests.
    #[must_use]
    pub fn free_disk(mut self, free: FreeDisk) -> Self {
        self.free_disk = free;
        self
    }
}

/// The text of a message's documents, for the session that is to read them.
struct Texts(Arc<Web>);

#[async_trait]
impl AttachmentTexts for Texts {
    async fn prepare(&self, attachments: &[ChatAttachment]) {
        let directory = self.0.attachments_dir();
        for attachment in attachments {
            if !matches!(attachment, ChatAttachment::ChatFileAttachment(_)) {
                continue;
            }
            let Ok(attachment) = serde_json::to_value(attachment) else {
                continue;
            };
            if let Some(path) = claims::path_of(&directory, &attachment) {
                self.0.documents().ensure(&path).await;
            }
        }
    }
}

/// What the routes and methods share.
struct Web {
    options: Need<ServerOptions>,
    env: Need<Env>,
    signer: Signer,
    descriptor: Arc<Descriptor>,
    immutable: OnceCell<HashSet<String>>,
    packer: Packer,
    last_sweep: Mutex<Option<i64>>,
    favicons: Want<dyn ProjectFavicons>,
    files: Want<dyn FileAssets>,
    reads: Want<dyn Reads>,
    host_media: Want<dyn HostMedia>,
    auth: Want<dyn SessionCheck>,
    spans: traces::BrowserSpans,
    dev: Want<DevWeb>,
    documents: std::sync::OnceLock<DocumentText>,
    app_icons: std::sync::OnceLock<AppIcons>,
    copies: copies::Making,
    reader: Reader,
    /// What large uploads in progress hold of the disk.
    room: room::Room,
    uploads: upload::Uploads,
}

impl Web {
    /// The extractor of attached documents' text.
    fn documents(&self) -> &DocumentText {
        self.documents.get_or_init(|| {
            DocumentText::with_reader(self.env.get().clock.clone(), self.reader.clone())
        })
    }

    /// The finder of native apps' icons.
    fn app_icons(&self) -> &AppIcons {
        self.app_icons.get_or_init(|| {
            let mac = cfg!(target_os = "macos").then(|| Mac {
                programs: "/usr/bin".into(),
                home: std::env::home_dir().unwrap_or_default(),
            });
            let base = &self.options.get().base_dir;
            let pictures = base.join("caches").join("native-app-icons");
            AppIcons::new(mac, pictures, Env::clone(self.env.get()))
        })
    }

    fn attachments_dir(&self) -> PathBuf {
        self.options.get().state_dir.join("attachments")
    }

    /// Clears old pending uploads, at most every quarter of an hour.
    async fn sweep_pending(&self, now: i64) {
        {
            let mut last = self
                .last_sweep
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if last.is_some_and(|at| now - at < upload::SWEEP_INTERVAL_MILLIS) {
                return;
            }
            *last = Some(now);
        }
        let deleted = store::sweep(&self.attachments_dir(), now).await;
        if deleted > 0 {
            tracing::info!(deleted, "removed expired attachment uploads");
        }
        self.copies.sweep(self.options.get(), now);
    }

    async fn immutable(&self) -> &HashSet<String> {
        self.immutable
            .get_or_init(|| async {
                match &self.options.get().static_dir {
                    Some(root) => static_files::immutable_files(root).await,
                    None => HashSet::new(),
                }
            })
            .await
    }

    /// `at_home`: at the port that is open for the devices of the account alone. An app stops there
    /// before it sends a pairing code or a token, which nothing would encrypt.
    async fn describe(&self, at_home: bool) -> Reply {
        let json = match self.descriptor.told().await {
            Ok(mut descriptor) => {
                if at_home {
                    descriptor[ACCOUNT_ONLY] = true.into();
                }
                talia_json::to_vec(&descriptor).map_err(Into::into)
            }
            Err(error) => Err(error),
        };
        match json {
            Ok(json) => {
                let mut reply = Reply::empty(StatusCode::OK);
                reply.set(header::CONTENT_TYPE, "application/json");
                reply.body = reply::Body::Bytes(json.into());
                reply
            }
            Err(error) => {
                tracing::error!(%error, "could not describe the environment");
                Reply::empty(StatusCode::INTERNAL_SERVER_ERROR)
            }
        }
    }

    async fn handle(&self, request: Request) -> Response {
        let (parts, body) = request.into_parts();
        if parts.method == Method::OPTIONS {
            return reply::preflight();
        }
        if parts.method == Method::POST && parts.uri.path() == traces::PATH {
            return traces::receive(self.auth.get(), &self.spans, &parts, body).await;
        }
        let mut reply = self.route(&parts, body).await;
        if let reply::Body::Bytes(bytes) = &mut reply.body {
            match self.packer.hold(std::mem::take(bytes)) {
                Some(held) => *bytes = held,
                None => reply = Reply::empty(StatusCode::SERVICE_UNAVAILABLE),
            }
        }
        let response = reply
            .send(&parts.method, &parts.headers, &self.packer)
            .await;
        // A video that is paused is not read on. The address says nothing about
        // who has it, and what is held in memory for the answer does not wait.
        let streamed = response.body().size_hint().exact().is_none();
        if streamed && response.status().is_success() && parts.uri.path().starts_with(assets::ROUTE)
        {
            BodyDeadline::allow_pauses_for(&parts.extensions);
        }
        response
    }

    async fn route(&self, parts: &axum::http::request::Parts, body: Body) -> Reply {
        let target = parts
            .uri
            .path_and_query()
            .map_or("/", axum::http::uri::PathAndQuery::as_str);
        // The URL parser resolves dot segments and decodes nothing.
        let Ok(url) = url::Url::parse(&format!("http://localhost{target}")) else {
            return Reply::text(StatusCode::BAD_REQUEST, "Bad Request");
        };
        let pathname = url.path();
        let raw = parts.uri.path();
        let read = parts.method == Method::GET || parts.method == Method::HEAD;
        // Before any file is read: the server would only throw the answer away.
        let asked = parts.extensions.get::<BodyDeadline>();
        if read && asked.is_some_and(|asked| asked.crowded() && !asked.vouched()) {
            return Reply::empty(StatusCode::SERVICE_UNAVAILABLE);
        }
        if read && raw == "/.well-known/t3/environment" {
            return self
                .describe(parts.extensions.get::<ViaHome>().is_some())
                .await;
        }
        if read && raw.starts_with(assets::ROUTE) {
            let suffix = pathname.get(assets::ROUTE.len()..).unwrap_or_default();
            let escape = url.query_pairs().any(|(name, _)| name == "t3-fullscreen");
            return serve::serve(self, suffix, escape, &parts.method, &parts.headers).await;
        }
        if parts.method == Method::POST && raw.starts_with(upload::ROUTE) {
            let token = pathname.get(upload::ROUTE.len()..).unwrap_or_default();
            let peer = parts.extensions.get::<ConnectInfo<SocketAddr>>();
            let incoming = upload::Incoming {
                route: route_of(&parts.headers, peer.map(|connected| connected.0.ip())),
                deadline: asked,
            };
            return upload::receive(self, token, &parts.headers, incoming, body).await;
        }
        if !read {
            return Reply::empty(StatusCode::NOT_FOUND);
        }
        if let Some(address) = self.dev.get().and_then(|dev| dev.url.as_deref()) {
            if dev::proxied(pathname) {
                return Reply::not_found();
            }
            // Other machines get the files: the development server is not
            // theirs to reach.
            if dev::on_this_machine(parts)
                && let Some(to) = dev::redirect(address, &url)
            {
                let mut reply = Reply::empty(StatusCode::FOUND);
                reply.set(header::LOCATION, &to);
                return reply;
            }
            if self.options.get().static_dir.is_none() {
                return waiting_for_a_build();
            }
        }
        match &self.options.get().static_dir {
            None => Reply::text(
                StatusCode::SERVICE_UNAVAILABLE,
                "No static directory configured and no dev URL set.",
            ),
            Some(root) => {
                static_files::serve(root, self.immutable().await, pathname, &parts.headers).await
            }
        }
    }
}

/// Upstream's page for a development server whose first build of the web app
/// is not there yet.
fn waiting_for_a_build() -> Reply {
    let mut reply = Reply::text(
        StatusCode::SERVICE_UNAVAILABLE,
        "<!doctype html><meta http-equiv=\"refresh\" content=\"2\"><p>Waiting for the first web \
         build. This page reloads by itself.</p>",
    );
    reply.set(header::CONTENT_TYPE, "text/html");
    reply.set(header::RETRY_AFTER, "2");
    reply
}

/// CORS and compression for the routes of other features, as upstream has them
/// around every route:
/// `router.layer(axum::middleware::from_fn(talia_web::around_routes))`.
///
/// JSON of unknown length (the whole-thread route streams it) is compressed and
/// stays without a length. Any other body whose size is not known goes out as
/// it is: an event stream may never end.
///
/// The MCP endpoint is no place for a browser and gets no CORS headers.
pub async fn around_routes(request: Request, next: Next) -> Response {
    let path = request.uri().path();
    if path == MCP_ROUTE || path.starts_with(MCP_UPSTREAMS) {
        let mut response = compress(request, next).await;
        reply::remove_cors(response.headers_mut());
        return response;
    }
    if request.method() == Method::OPTIONS {
        return reply::preflight();
    }
    compress(request, next).await
}

/// `MCP_HTTP_PATH`, and the user's own servers behind it.
const MCP_ROUTE: &str = "/mcp";
const MCP_UPSTREAMS: &str = "/mcp/up/";

async fn compress(request: Request, next: Next) -> Response {
    let method = request.method().clone();
    let headers = request.headers().clone();
    let mut response = next.run(request).await;
    let size = response.body().size_hint().exact();
    let left_alone = match size {
        None => !reply::is_json(response.headers()),
        Some(size) => size == 0,
    };
    if left_alone || response.status().is_informational() {
        reply::add_cors(response.headers_mut());
        return response;
    }
    reply::around(response, &method, &headers).await
}

impl Feature for WebFeature {
    fn name(&self) -> &'static str {
        "web"
    }

    fn register(&self, app: &mut Registry) {
        let options = app.needs::<ServerOptions>();
        let env = app.needs::<Env>();
        let settings = app.wants::<dyn SettingsReader>();
        let dev = app.wants::<DevWeb>();

        let built = &mut app.slot::<EnvironmentCapabilities>().0;
        built.insert("attachmentUploads".to_owned(), Value::Bool(true));
        built.insert(
            "fileAttachments".to_owned(),
            json!({ "maxUploadBytes": upload::MAX_FILE_BYTES }),
        );
        built.insert("wsAckWindow".to_owned(), json!(MAX_SOCKET_ACK_WINDOW));
        let capabilities = app.needs::<EnvironmentCapabilities>();

        let descriptor = Descriptor::new(
            options.clone(),
            env.clone(),
            settings,
            capabilities,
            app.wants::<dyn ServerUpdates>(),
            app.wants::<dyn AlwaysOn>(),
            self.host.clone(),
        );
        app.provides::<dyn Environment>(descriptor.clone());

        let web = Arc::new(Web {
            signer: Signer::new(signer::ASSET_KEY, options.clone(), self.random.clone()),
            options,
            env,
            descriptor,
            immutable: OnceCell::new(),
            packer: Packer::default(),
            last_sweep: Mutex::new(None),
            favicons: app.wants::<dyn ProjectFavicons>(),
            files: app.wants::<dyn FileAssets>(),
            reads: app.wants::<dyn Reads>(),
            host_media: app.wants::<dyn HostMedia>(),
            auth: app.wants::<dyn SessionCheck>(),
            spans: app.slot::<traces::BrowserSpans>().clone(),
            dev,
            documents: std::sync::OnceLock::new(),
            app_icons: std::sync::OnceLock::new(),
            copies: copies::Making::default(),
            reader: self.reader.clone(),
            room: room::Room::new(self.free_disk.clone()),
            uploads: upload::Uploads::default(),
        });

        let stopping = web.clone();
        app.on_stop(move || {
            let web = stopping.clone();
            async move {
                web.uploads.stop(web.env.get().clock.as_ref()).await;
                Ok(())
            }
        });

        let handler = web.clone();
        app.http_fallback(axum::routing::any(move |request: Request| {
            let web = handler.clone();
            async move { web.handle(request).await }
        }));

        macro_rules! method {
            ($name:literal, $run:path) => {{
                let web = web.clone();
                app.unary($name, move |request: RpcRequest| {
                    let web = web.clone();
                    async move { $run(&web, &request.payload).await }
                });
            }};
        }
        method!("attachments.createUploadUrl", upload::create_url);
        method!("attachments.delete", upload::delete);
        method!("assets.createUrl", assets::create_url);
        method!("assets.persistChatAttachments", persist::run);

        app.provides::<dyn talia_kernel::PendingUploads>(Arc::new(pending::Pending(web.clone())));
        app.provides::<dyn AttachmentTexts>(Arc::new(Texts(web.clone())));

        let ready = web;
        app.on_start(Phase::Configure, move |_stop| {
            let web = ready.clone();
            async move {
                web.immutable().await;
                let now = web.env.get().clock.now_millis();
                web.copies.sweep(web.options.get(), now);
                Ok(web.descriptor.prepare().await?)
            }
        });
    }
}

#[cfg(test)]
mod attachment_text_tests {
    use super::*;

    #[test]
    fn a_file_of_a_message_is_found_where_it_was_stored() {
        let attachment: ChatAttachment = serde_json::from_value(json!({
            "type": "file",
            "id": "thread-1",
            "name": "Report.DOCX",
            "mimeType": "application/octet-stream",
            "sizeBytes": 1,
        }))
        .expect("a file attachment");
        assert!(matches!(attachment, ChatAttachment::ChatFileAttachment(_)));
        let attachment = serde_json::to_value(&attachment).expect("written");
        let found = claims::path_of(std::path::Path::new("/a"), &attachment);
        assert_eq!(found, Some("/a/thread-1.docx".into()));
    }
}
