//! The requests of a sign-in: the two metadata documents (RFC 9728, RFC 8414),
//! client registration (RFC 7591) and the token endpoint. No redirect is
//! followed, so no code or token leaves for an address nobody checked; nothing
//! of a request or an answer is logged.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use http_body_util::{BodyExt as _, Full};
use hyper::body::{Bytes, Incoming};
use hyper::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderValue, USER_AGENT};
use hyper::{Method, Request, StatusCode};
use serde_json::{Map, Value, json};
use talia_prims::{Clock, js, timeout};
use url::Url;

use super::grant::same_identifier;
use crate::outbound::{self, Outbound};

/// How long a request of a sign-in may take, its answer included.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// Metadata and token answers are small JSON; a larger body is not one to hold.
const MAX_RESPONSE_BYTES: usize = 256 * 1024;
/// RFC 6749 token error codes; anything else a server sends is not shown.
const OAUTH_ERROR_CODES: [&str; 9] = [
    "invalid_request",
    "invalid_client",
    "invalid_grant",
    "unauthorized_client",
    "unsupported_grant_type",
    "invalid_scope",
    "access_denied",
    "server_error",
    "temporarily_unavailable",
];

/// What the two metadata documents of a server say.
#[derive(Clone)]
pub(super) struct Discovery {
    pub issuer: String,
    pub authorization_endpoint: Url,
    pub token_endpoint: String,
    pub registration_endpoint: Option<String>,
    pub scopes: Vec<String>,
    pub basic_auth_only: bool,
}

/// Where the requests of a sign-in go through.
pub(super) struct Wire<'a> {
    pub outbound: &'a Outbound,
    pub clock: &'a Arc<dyn Clock>,
}

type Body = Option<Map<String, Value>>;

/// An answer of the token endpoint.
pub(super) struct Tokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at: Option<f64>,
}

pub(super) enum TokenFailure {
    Unreachable,
    /// The endpoint said no: the code it gave, if it is one of RFC 6749's.
    Refused {
        status: StatusCode,
        code: &'static str,
    },
}

/// The body as text, or `None` once it passes [`MAX_RESPONSE_BYTES`]; it is
/// read no further.
async fn capped(mut body: Incoming) -> Option<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    while let Some(frame) = body.frame().await {
        let Ok(data) = frame.ok()?.into_data() else {
            continue;
        };
        if bytes.len() + data.len() > MAX_RESPONSE_BYTES {
            return Some(None);
        }
        bytes.extend_from_slice(&data);
    }
    Some(Some(bytes))
}

fn request(method: Method, url: &str) -> Option<Request<Full<Bytes>>> {
    let mut request = Request::builder()
        .method(method)
        .uri(url)
        .body(Full::default())
        .ok()?;
    let headers = request.headers_mut();
    headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
    headers.insert(USER_AGENT, HeaderValue::from_static("talia"));
    Some(request)
}

fn post(url: &str, content_type: &'static str, body: String) -> Option<Request<Full<Bytes>>> {
    let mut request = request(Method::POST, url)?;
    let headers = request.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    *request.body_mut() = Full::new(Bytes::from(body));
    Some(request)
}

fn string(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str)
}

impl Wire<'_> {
    /// Status and a JSON object body. `None`: no answer in time.
    async fn send(&self, request: Request<Full<Bytes>>) -> Option<(StatusCode, Body)> {
        let answered = async {
            let response = self.outbound.send(request, self.clock).await?;
            let status = response.status();
            let bytes = capped(response.into_body()).await?;
            let body = bytes.and_then(|bytes| {
                let text = String::from_utf8_lossy(&bytes);
                serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
            });
            Some((status, body))
        };
        timeout(&**self.clock, REQUEST_TIMEOUT, answered).await?
    }

    async fn metadata(&self, url: &str) -> Body {
        match self.send(request(Method::GET, url)?).await? {
            (StatusCode::OK, body) => body,
            _ => None,
        }
    }

    /// A server may name its resource metadata only in the challenge to an
    /// unauthenticated request (RFC 9728 §5.1). Only an address on the
    /// server's own origin is followed.
    async fn challenged(&self, resource: &Url) -> Body {
        let mut plain = request(Method::GET, resource.as_str())?;
        // As upstream's probe: a server may refuse to challenge a caller that
        // asks for JSON only.
        let any = HeaderValue::from_static("*/*");
        plain.headers_mut().insert(ACCEPT, any);
        let answered = self.outbound.send(plain, self.clock);
        let response = timeout(&**self.clock, REQUEST_TIMEOUT, answered).await??;
        if response.status() != StatusCode::UNAUTHORIZED {
            return None;
        }
        let challenges = response.headers().get_all(hyper::header::WWW_AUTHENTICATE);
        let challenge: Vec<&str> = (challenges.iter())
            .filter_map(|value| value.to_str().ok())
            .collect();
        let challenge = challenge.join(", ");
        let pattern = regex::Regex::new(r#"(?i)resource_metadata="([^"]+)""#).ok()?;
        let named = pattern.captures(&challenge)?.get(1)?.as_str();
        let url = outbound::destination(named)?;
        if url.origin() != resource.origin() {
            return None;
        }
        self.metadata(url.as_str()).await
    }

    /// RFC 9728 resource metadata, then RFC 8414 server metadata. `None` when
    /// the server takes no OAuth.
    pub(super) async fn discover(&self, url: &str) -> Option<Discovery> {
        let resource = outbound::destination(url)?;
        let origin = resource.origin().ascii_serialization();
        let path = match resource.path() {
            "/" => "",
            path => path,
        };
        let well_known = format!("{origin}/.well-known/oauth-protected-resource");
        let mut protected = self.metadata(&format!("{well_known}{path}")).await;
        if protected.is_none() {
            protected = self.metadata(&well_known).await;
        }
        if protected.is_none() {
            protected = self.challenged(&resource).await;
        }
        let protected = protected.as_ref();
        // A resource document naming another resource describes some other
        // server (RFC 9728 §3.3).
        let named = string(protected.and_then(|document| document.get("resource")));
        if named.is_some_and(|named| !same_identifier(named, url)) {
            return None;
        }
        let servers = protected.and_then(|document| document.get("authorization_servers"));
        let first = string(servers.and_then(|servers| servers.get(0)));
        let issuer = outbound::destination(first.unwrap_or(&origin))?;
        let origin = issuer.origin().ascii_serialization();
        let path = match issuer.path() {
            "/" => "",
            path => path,
        };
        let mut server = self
            .metadata(&format!(
                "{origin}/.well-known/oauth-authorization-server{path}"
            ))
            .await;
        if server.is_none() {
            let url = format!("{origin}/.well-known/openid-configuration{path}");
            server = self.metadata(&url).await;
        }
        // OpenID Connect Discovery appends to an issuer's path instead.
        if server.is_none() && !path.is_empty() {
            let url = format!("{origin}{path}/.well-known/openid-configuration");
            server = self.metadata(&url).await;
        }
        discovery_from(issuer.as_str(), protected, server.as_ref())
    }

    /// Registers this server as a client. `None`: no answer. `Some(None)`: an
    /// answer without a client.
    pub(super) async fn register(
        &self,
        endpoint: &str,
        redirect_uri: &str,
    ) -> Option<Option<(String, Option<String>)>> {
        // The name upstream registers: the authorization page shows it.
        let body = json!({
            "client_name": "T3 Code",
            "redirect_uris": [redirect_uri],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
        });
        let request = post(endpoint, "application/json", talia_json::stringify(&body))?;
        let (_, body) = self.send(request).await?;
        let field = |name| string(body.as_ref()?.get(name)).map(str::to_owned);
        Some(field("client_id").map(|id| (id, field("client_secret"))))
    }

    /// One request of the token endpoint: `form`, then the client.
    pub(super) async fn token(
        &self,
        endpoint: &str,
        form: &[(&str, &str)],
        client_id: &str,
        secret: Option<&str>,
        basic_auth_only: bool,
    ) -> Result<Tokens, TokenFailure> {
        let (fields, basic) = client_fields(form, client_id, secret, basic_auth_only);
        let content_type = "application/x-www-form-urlencoded";
        let mut request = post(endpoint, content_type, fields).ok_or(TokenFailure::Unreachable)?;
        if let Some(basic) = basic {
            let mut value = HeaderValue::from_str(&basic).map_err(|_| TokenFailure::Unreachable)?;
            value.set_sensitive(true);
            request.headers_mut().insert(AUTHORIZATION, value);
        }
        let (status, body) = (self.send(request).await).ok_or(TokenFailure::Unreachable)?;
        let field = |name| body.as_ref().and_then(|body| body.get(name));
        if status == StatusCode::OK
            && let Some(access_token) = string(field("access_token"))
        {
            #[allow(clippy::cast_precision_loss, reason = "a time in milliseconds")]
            let now = self.clock.now_millis() as f64;
            let expires_in = field("expires_in").and_then(Value::as_f64);
            return Ok(Tokens {
                access_token: access_token.to_owned(),
                refresh_token: string(field("refresh_token")).map(str::to_owned),
                expires_at: expires_in.map(|seconds| now + seconds * 1000.0),
            });
        }
        // The server's error code only: some descriptions echo the request.
        let sent = string(field("error"));
        let code = OAUTH_ERROR_CODES
            .into_iter()
            .find(|code| Some(*code) == sent)
            .unwrap_or_default();
        Err(TokenFailure::Refused { status, code })
    }
}

/// The form of a token request and, for a server that takes the secret only
/// that way, its `Authorization`.
fn client_fields(
    form: &[(&str, &str)],
    client_id: &str,
    secret: Option<&str>,
    basic_auth_only: bool,
) -> (String, Option<String>) {
    let mut fields = url::form_urlencoded::Serializer::new(String::new());
    fields
        .extend_pairs(form)
        .append_pair("client_id", client_id);
    let mut basic = None;
    if let Some(secret) = secret {
        if basic_auth_only {
            let part = |text| js::encode_uri_component(text).unwrap_or_default();
            let pair = format!("{}:{}", part(client_id), part(secret));
            basic = Some(format!("Basic {}", STANDARD.encode(pair)));
        } else {
            fields.append_pair("client_secret", secret);
        }
    }
    (fields.finish(), basic)
}

fn discovery_from(
    issuer: &str,
    protected: Option<&Map<String, Value>>,
    server: Option<&Map<String, Value>>,
) -> Option<Discovery> {
    let server = server?;
    // The metadata must name the issuer it was fetched for, or another
    // server's endpoints could stand in for it (RFC 8414 §3.3).
    if !same_identifier(string(server.get("issuer"))?, issuer) {
        return None;
    }
    // Codes, verifiers, client secrets and refresh tokens go to these, so each
    // must pass the same policy as the server itself.
    let endpoint = |name| string(server.get(name)).and_then(outbound::destination);
    let scopes = protected.and_then(|document| document.get("scopes_supported"));
    let scopes = scopes.and_then(Value::as_array).map(|scopes| {
        let text = scopes.iter().filter_map(Value::as_str);
        text.map(str::to_owned).collect()
    });
    let basic_auth_only = match server.get("token_endpoint_auth_methods_supported") {
        // RFC 8414 §2: without the list, the server takes `client_secret_basic`.
        None => true,
        Some(Value::Array(methods)) => {
            let has = |name| methods.iter().any(|method| method.as_str() == Some(name));
            has("client_secret_basic") && !has("client_secret_post")
        }
        Some(_) => false,
    };
    Some(Discovery {
        issuer: issuer.to_owned(),
        authorization_endpoint: endpoint("authorization_endpoint")?,
        token_endpoint: endpoint("token_endpoint")?.to_string(),
        registration_endpoint: endpoint("registration_endpoint").map(String::from),
        scopes: scopes.unwrap_or_default(),
        basic_auth_only,
    })
}
