//! The `axum` side: the upgrade request of upstream's `GET /ws`.

use std::future::Future;
use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Version, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use hyper::upgrade::{OnUpgrade, Upgraded};
use hyper_util::rt::TokioIo;
use talia_prims::Clock;

use crate::connection::{Connection, Options};
use crate::router::{ConnectionContext, Router};
use crate::websocket::{Deflate, serve_socket};

/// The protocol version the web client asks for.
const ORCHESTRATION_PROTOCOL: &str = "2";

const INCOMPATIBLE: &str = r#"{"code":"orchestration_protocol_incompatible","message":"Update this client to one that supports orchestration protocol 2.","orchestrationProtocolVersion":2}"#;

/// RFC 6455 section 1.3.
const ACCEPT_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/// The client does not speak this protocol version: HTTP 426.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the client does not speak orchestration protocol 2")]
pub struct UpgradeRejection;

impl IntoResponse for UpgradeRejection {
    fn into_response(self) -> Response {
        (
            StatusCode::UPGRADE_REQUIRED,
            [(header::CONTENT_TYPE, "application/json")],
            INCOMPATIBLE,
        )
            .into_response()
    }
}

/// An upgrade request for the RPC socket.
///
/// As upstream does, extracting it answers only the protocol version check.
/// Whether the request really asks for a WebSocket is checked by
/// [`Self::on_upgrade`], so that a handler can refuse to authenticate it
/// first. List it before any extractor that rejects.
#[derive(Debug)]
pub struct RpcUpgrade {
    on_upgrade: Option<OnUpgrade>,
    method: Method,
    version: Version,
    headers: HeaderMap,
    query: String,
    compression: bool,
}

impl<S: Send + Sync> FromRequestParts<S> for RpcUpgrade {
    type Rejection = UpgradeRejection;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let query = parts.uri.query().unwrap_or_default().to_owned();
        let version = url::form_urlencoded::parse(query.as_bytes())
            .find(|(name, _)| name == "orchestrationProtocol");
        if version.is_none_or(|(_, version)| version != ORCHESTRATION_PROTOCOL) {
            return Err(UpgradeRejection);
        }
        Ok(Self {
            on_upgrade: parts.extensions.remove::<OnUpgrade>(),
            method: parts.method.clone(),
            version: parts.version,
            headers: parts.headers.clone(),
            query,
            compression: true,
        })
    }
}

impl RpcUpgrade {
    #[must_use]
    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }

    /// The query string, where a browser puts its credentials.
    #[must_use]
    pub fn query(&self) -> &str {
        &self.query
    }

    /// Whether to negotiate `permessage-deflate` when the client offers it.
    /// Upstream turns it off for the desktop app's own session.
    #[must_use]
    pub fn compression(mut self, allowed: bool) -> Self {
        self.compression = allowed;
        self
    }

    /// Answers the upgrade and runs `callback` with the socket. A request that
    /// is not a WebSocket upgrade gets a 400.
    pub fn on_upgrade<F, Fut>(mut self, callback: F) -> Response
    where
        F: FnOnce(RpcSocket) -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let (Some((accept, deflate)), Some(on_upgrade)) = (self.accept(), self.on_upgrade.take())
        else {
            return StatusCode::BAD_REQUEST.into_response();
        };

        let mut response = StatusCode::SWITCHING_PROTOCOLS.into_response();
        let headers = response.headers_mut();
        headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
        headers.insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
        headers.insert(header::SEC_WEBSOCKET_ACCEPT, accept);
        // `ws` picks the first subprotocol a client offers.
        if let Some(protocol) = self
            .headers
            .get(header::SEC_WEBSOCKET_PROTOCOL)
            .and_then(|offered| offered.to_str().ok())
            .and_then(|offered| offered.split(',').next())
            .and_then(|first| HeaderValue::from_str(first.trim()).ok())
        {
            headers.insert(header::SEC_WEBSOCKET_PROTOCOL, protocol);
        }
        let deflate = deflate.and_then(|(terms, answer)| {
            let answer = HeaderValue::from_str(&answer).ok()?;
            headers.insert(header::SEC_WEBSOCKET_EXTENSIONS, answer);
            Some(terms)
        });

        let options = Options::from_query(&self.query);
        let request_headers = header_list(&self.headers);
        tokio::spawn(async move {
            match on_upgrade.await {
                Ok(upgraded) => {
                    callback(RpcSocket {
                        io: TokioIo::new(upgraded),
                        deflate,
                        options,
                        headers: request_headers,
                    })
                    .await;
                }
                Err(error) => tracing::debug!(%error, "the upgrade did not finish"),
            }
        });
        response
    }

    /// The `Sec-WebSocket-Accept` value and the compression terms, if this is
    /// a WebSocket upgrade `ws` would take.
    fn accept(&self) -> Option<(HeaderValue, Option<(Deflate, String)>)> {
        let text = |name| self.headers.get(name).and_then(|value| value.to_str().ok());
        if self.method != Method::GET || self.version != Version::HTTP_11 {
            return None;
        }
        if !text(header::UPGRADE)?.eq_ignore_ascii_case("websocket") {
            return None;
        }
        let connection = text(header::CONNECTION)?;
        if !connection
            .split(',')
            .any(|option| option.trim().eq_ignore_ascii_case("upgrade"))
        {
            return None;
        }
        if !matches!(text(header::SEC_WEBSOCKET_VERSION)?, "13" | "8") {
            return None;
        }
        // `ws` checks only the shape: 16 bytes in base64.
        let key = text(header::SEC_WEBSOCKET_KEY)?;
        let digits = key.strip_suffix("==").filter(|digits| digits.len() == 22)?;
        if !digits
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'+' || byte == b'/')
        {
            return None;
        }
        let offers = self.headers.get(header::SEC_WEBSOCKET_EXTENSIONS);
        let deflate = match offers {
            Some(offers) if self.compression => Deflate::negotiate(offers.to_str().ok()?).ok()?,
            _ => None,
        };
        let digest = ring::digest::digest(
            &ring::digest::SHA1_FOR_LEGACY_USE_ONLY,
            format!("{key}{ACCEPT_GUID}").as_bytes(),
        );
        let accept = HeaderValue::from_str(&STANDARD.encode(digest)).ok()?;
        Some((accept, deflate))
    }
}

/// Lowercase names, with repeated ones joined, as Node hands them to upstream.
fn header_list(headers: &HeaderMap) -> Vec<(String, String)> {
    headers
        .keys()
        .map(|name| {
            let values: Vec<_> = headers
                .get_all(name)
                .iter()
                .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
                .collect();
            (name.as_str().to_owned(), values.join(", "))
        })
        .collect()
}

/// An upgraded RPC socket, not yet served.
pub struct RpcSocket {
    io: TokioIo<Upgraded>,
    deflate: Option<Deflate>,
    options: Options,
    headers: Vec<(String, String)>,
}

impl RpcSocket {
    /// What the connection will run with: the client's choices and the
    /// defaults.
    pub fn options_mut(&mut self) -> &mut Options {
        &mut self.options
    }

    /// Serves `router` until the client leaves, or until `close` resolves to
    /// the code to close with: [`crate::close_code::NORMAL`] for a revoked
    /// session, [`crate::close_code::GOING_AWAY`] for a shutdown.
    pub async fn serve(
        self,
        router: Arc<Router>,
        mut context: ConnectionContext,
        clock: Arc<dyn Clock>,
        close: impl Future<Output = u16>,
    ) {
        context.set_headers(self.headers);
        let (connection, outbound) = Connection::new(router, context, self.options, clock);
        serve_socket(self.io, self.deflate, connection, outbound, close).await;
    }
}
