//! Letting another environment in: it registers, shows a pairing code, and
//! exchanges the grant it gets for the token of its session. It is MCP's OAuth
//! with nothing stored before the code was good: a client id is its own signed
//! registration. Upstream: `auth/McpOAuth.ts`.
//!
//! Upstream signs outside agents in the same way. talia does not serve them
//! yet, so only links can register.

pub(crate) mod http;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use axum::http::request::Parts;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, KeyInit as _, Mac as _};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use talia_app::{Need, Refusals, Sender};
use talia_auth::{LinkRefused, LinkSessions};
use talia_contracts_rpc::AuthMcpClientAccess as Access;
use talia_kernel::Env;
use talia_prims::{Random, js};
use url::Url;

/// How a link says what it is when it registers.
pub(crate) const SOFTWARE_ID: &str = "t3code-peer-link";
/// The file under `secrets/` with the key that signs client ids.
const KEY_NAME: &str = "mcp-oauth-signing-key";
const GRANT_TTL_MILLIS: i64 = 60_000;
const MAX_NAME: i64 = 100;
const MAX_REDIRECTS: usize = 10;
const MAX_REDIRECT: usize = 512;
/// Past five addresses the id has to stay short enough for a request line.
const MAX_REDIRECTS_OF_ANY_LENGTH: usize = 5;
const MAX_CLIENT_ID: usize = 10_240;

/// The addresses of this server as the request named it.
pub(crate) struct Urls {
    pub issuer: String,
    pub resource: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct ClientId {
    v: u8,
    n: String,
    r: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    p: Option<u8>,
}

pub(crate) struct Registered {
    pub client_id: String,
    pub name: String,
    pub redirect_uris: Vec<String>,
}

/// An authorization request that was checked.
pub(crate) struct Authorization {
    client_id: String,
    name: String,
    redirect_uri: String,
    challenge: String,
    state: Option<String>,
    resource: String,
    issuer: String,
}

/// `AuthMcpAuthorizationRequest`: every field is checked here, not by its type.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct AuthorizationRequest {
    #[serde(deserialize_with = "present")]
    response_type: Option<String>,
    #[serde(deserialize_with = "present")]
    client_id: Option<String>,
    #[serde(deserialize_with = "present")]
    redirect_uri: Option<String>,
    #[serde(deserialize_with = "present")]
    code_challenge: Option<String>,
    #[serde(deserialize_with = "present")]
    code_challenge_method: Option<String>,
    #[serde(deserialize_with = "present")]
    state: Option<String>,
    #[serde(deserialize_with = "present")]
    resource: Option<String>,
}

/// A key that may be left out, but not be `null`.
fn present<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Option<String>, D::Error> {
    String::deserialize(from).map(Some)
}

pub(crate) enum NotAuthorized {
    /// Told to whoever asks; an address nobody vouched for is never used.
    Page(String),
    /// Told to the client through the address it registered.
    Redirect(String),
}

/// An OAuth error and what it says.
#[derive(Debug, Serialize)]
pub(crate) struct Refusal {
    pub error: &'static str,
    pub error_description: String,
}

fn refusal(error: &'static str, description: impl Into<String>) -> Refusal {
    Refusal {
        error,
        error_description: description.into(),
    }
}

struct Grant {
    client_id: String,
    name: String,
    redirect_uri: String,
    challenge: String,
    resource: String,
    access: Access,
    revocations: u64,
    expires_at: i64,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct TokenRequest {
    pub grant_type: Option<String>,
    pub code: Option<String>,
    pub redirect_uri: Option<String>,
    pub client_id: Option<String>,
    pub code_verifier: Option<String>,
    pub resource: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct TokenAnswer {
    access_token: String,
    token_type: &'static str,
    expires_in: i64,
    scope: &'static str,
}

pub(crate) struct Accept {
    pub env: Need<Env>,
    pub sessions: Need<dyn LinkSessions>,
    pub random: Arc<dyn Random>,
    pub key: OnceLock<Vec<u8>>,
    grants: Mutex<HashMap<String, Grant>>,
    /// Codes that made no link, for the log.
    refusals: Refusals,
}

/// The key of client ids; made on the first start.
pub(crate) fn signing_key(
    files: &talia_settings::SecretFiles,
    random: &dyn Random,
) -> Result<Vec<u8>, talia_settings::SecretError> {
    if let Some(key) = files.get(KEY_NAME)?.filter(|key| !key.is_empty()) {
        return Ok(key);
    }
    let mut key = vec![0; 32];
    random.fill(&mut key);
    files.set(KEY_NAME, &key)?;
    Ok(key)
}

fn is_own_host(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

fn redirect(uri: &str) -> Option<Url> {
    if js::utf16_len(uri) > MAX_REDIRECT || uri.contains('#') {
        return None;
    }
    let url = Url::parse(uri).ok()?;
    let own = url.host_str().is_some_and(is_own_host);
    let allowed = url.scheme() == "https" || (url.scheme() == "http" && own);
    let bare = url.username().is_empty() && url.password().unwrap_or_default().is_empty();
    (allowed && bare).then_some(url)
}

/// On this machine any port will do; elsewhere the address is the one registered.
fn same_redirect(registered: &str, presented: &str) -> bool {
    let (Some(left), Some(right)) = (redirect(registered), redirect(presented)) else {
        return false;
    };
    if left.scheme() == "https" || right.scheme() == "https" {
        return left == right;
    }
    let query = |url: &Url| url.query().unwrap_or_default().to_owned();
    left.host_str() == right.host_str()
        && left.path() == right.path()
        && query(&left) == query(&right)
}

fn is_resource(urls: &Urls, presented: Option<&str>) -> bool {
    let Some(presented) = presented else {
        return true;
    };
    if presented.contains(['#', '?']) {
        return false;
    }
    Url::parse(presented).is_ok_and(|url| {
        let bare = url.username().is_empty() && url.password().unwrap_or_default().is_empty();
        let origin = url.origin().ascii_serialization();
        bare && format!("{origin}{}", url.path().trim_end_matches('/')) == urls.resource
    })
}

fn redirect_with(uri: &str, parameters: &[(&str, Option<&str>)]) -> String {
    let Ok(mut url) = Url::parse(uri) else {
        return uri.to_owned();
    };
    let given: Vec<(&str, &str)> = parameters
        .iter()
        .filter_map(|(name, value)| Some((*name, (*value)?)))
        .collect();
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(name, _)| !given.iter().any(|(given, _)| given == name))
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    url.query_pairs_mut()
        .clear()
        .extend_pairs(kept)
        .extend_pairs(given);
    url.into()
}

/// The text between 43 and 128 characters that PKCE wants.
fn is_verifier(text: &str) -> bool {
    (43..=128).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-._~".contains(&byte))
}

fn is_challenge(text: &str) -> bool {
    text.len() == 43
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
}

fn proves(verifier: &str, challenge: &str) -> bool {
    // The challenge was public; comparing it needs no care about time.
    is_verifier(verifier)
        && URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())) == challenge
}

fn scope_of(access: Access) -> &'static str {
    match access {
        Access::ReadOnly => "orchestration:read",
        Access::FullAccess => {
            "orchestration:read orchestration:operate settings:write source-control:write"
        }
        _ => "orchestration:read orchestration:operate",
    }
}

impl Accept {
    pub(crate) fn new(
        env: Need<Env>,
        sessions: Need<dyn LinkSessions>,
        random: Arc<dyn Random>,
    ) -> Self {
        Self {
            env,
            sessions,
            random,
            key: OnceLock::new(),
            grants: Mutex::default(),
            refusals: Refusals::new("Refused a pairing code."),
        }
    }

    pub(crate) fn refused_code(&self, parts: &Parts) {
        let from = Sender::of(&parts.headers, &parts.extensions);
        let clock = &self.env.get().clock;
        self.refusals.note(clock, "a code that makes no link", from);
    }

    fn now(&self) -> i64 {
        self.env.get().clock.now_millis()
    }

    /// `None` until the start hook has read the key.
    fn mac(&self, body: &str) -> Option<Hmac<Sha256>> {
        let mac = Hmac::<Sha256>::new_from_slice(self.key.get()?).ok()?;
        Some(mac.chain_update(format!("mcp-client-id.{body}").as_bytes()))
    }

    fn sign(&self, client: &ClientId) -> Option<String> {
        let body = URL_SAFE_NO_PAD.encode(talia_json::to_string(client).ok()?);
        let signature = URL_SAFE_NO_PAD.encode(self.mac(&body)?.finalize().into_bytes());
        Some(format!("{body}.{signature}"))
    }

    fn client(&self, id: &str) -> Option<ClientId> {
        let (body, signature) = id.split_once('.')?;
        let signature = URL_SAFE_NO_PAD.decode(signature).ok()?;
        self.mac(body)?.verify_slice(&signature).ok()?;
        let client: ClientId = talia_json::from_slice(&URL_SAFE_NO_PAD.decode(body).ok()?).ok()?;
        (client.v == 1).then_some(client)
    }

    pub(crate) fn register(
        &self,
        name: Option<&str>,
        redirect_uris: Vec<String>,
        software_id: Option<&str>,
    ) -> Result<Registered, Refusal> {
        let name = Some(js::trim(name.unwrap_or_default())).filter(|name| !name.is_empty());
        let name = js::slice(name.unwrap_or("MCP client"), 0, Some(MAX_NAME)).into_owned();
        if redirect_uris.is_empty() || redirect_uris.len() > MAX_REDIRECTS {
            return Err(refusal(
                "invalid_redirect_uri",
                format!("Register between 1 and {MAX_REDIRECTS} redirect URIs."),
            ));
        }
        if !redirect_uris.iter().all(|uri| redirect(uri).is_some()) {
            return Err(refusal(
                "invalid_redirect_uri",
                "Redirect URIs must be https, or http on localhost, 127.0.0.1 or [::1].",
            ));
        }
        if software_id != Some(SOFTWARE_ID) {
            return Err(refusal(
                "invalid_client_metadata",
                "This server only signs in linked environments. It does not serve agents from \
                 outside yet.",
            ));
        }
        let client = ClientId {
            v: 1,
            n: name,
            r: redirect_uris,
            p: Some(1),
        };
        let client_id = self
            .sign(&client)
            .ok_or_else(|| refusal("invalid_client_metadata", "The server is still starting."))?;
        if client.r.len() > MAX_REDIRECTS_OF_ANY_LENGTH && client_id.len() > MAX_CLIENT_ID {
            return Err(refusal(
                "invalid_redirect_uri",
                "Redirect URIs are too long to fit in an authorization request.",
            ));
        }
        Ok(Registered {
            client_id,
            name: client.n,
            redirect_uris: client.r,
        })
    }

    pub(crate) fn authorization(
        &self,
        urls: Urls,
        request: AuthorizationRequest,
    ) -> Result<Authorization, NotAuthorized> {
        let page = |text: &str| Err(NotAuthorized::Page(text.to_owned()));
        let client_id = request.client_id.unwrap_or_default();
        // An id of an outside agent, signed by an upstream server whose home
        // this was, is one this server does not know.
        let client = self.client(&client_id).filter(|client| client.p == Some(1));
        let Some(client) = client else {
            let issuer = Url::parse(&urls.issuer).ok();
            let own = issuer.is_some_and(|url| url.host_str().is_some_and(is_own_host));
            return page(if own {
                "This T3 Code server doesn't recognize the app. If your agent runs on another \
                 computer, open this link on that computer."
            } else {
                "This sign-in link names an unknown app. Start the sign-in again from it."
            });
        };
        let redirect_uri = request.redirect_uri.filter(|uri| {
            client
                .r
                .iter()
                .any(|registered| same_redirect(registered, uri))
        });
        let Some(redirect_uri) = redirect_uri else {
            return page("This sign-in link sends you to an address the app did not register.");
        };
        let fail = |error: &str, description: &str| {
            Err(NotAuthorized::Redirect(redirect_with(
                &redirect_uri,
                &[
                    ("error", Some(error)),
                    ("error_description", Some(description)),
                    ("state", request.state.as_deref()),
                    ("iss", Some(&urls.issuer)),
                ],
            )))
        };
        if request.response_type.as_deref() != Some("code") {
            return fail(
                "unsupported_response_type",
                "Only response_type=code is supported.",
            );
        }
        let challenge = request
            .code_challenge
            .filter(|challenge| is_challenge(challenge))
            .filter(|_| request.code_challenge_method.as_deref() == Some("S256"));
        let Some(challenge) = challenge else {
            return fail(
                "invalid_request",
                "PKCE with code_challenge_method=S256 is required.",
            );
        };
        if !is_resource(&urls, request.resource.as_deref()) {
            let text = format!("This server only issues tokens for {}.", urls.resource);
            return fail("invalid_target", &text);
        }
        Ok(Authorization {
            client_id,
            name: client.n,
            redirect_uri,
            challenge,
            state: request.state,
            resource: urls.resource,
            issuer: urls.issuer,
        })
    }

    /// Spends the code and answers with where the grant goes.
    pub(crate) async fn approve(
        &self,
        authorization: Authorization,
        access: Access,
        code: &str,
    ) -> Result<String, String> {
        let sessions = self.sessions.get();
        // Read first, so that "revoke all others" ends this sign-in whenever it
        // lands from here on.
        let revocations = sessions.revocations();
        let spent = sessions.spend_code(code, access).await;
        spent.map_err(|refused| refused.to_string())?;
        let mut bytes = [0; 32];
        self.random.fill(&mut bytes);
        let grant = URL_SAFE_NO_PAD.encode(bytes);
        tracing::info!(
            client = authorization.name,
            access = access.as_str(),
            "Approved the sign-in of a linked environment."
        );
        let answer = redirect_with(
            &authorization.redirect_uri,
            &[
                ("code", Some(&grant)),
                ("state", authorization.state.as_deref()),
                ("iss", Some(&authorization.issuer)),
            ],
        );
        let now = self.now();
        let mut grants = self.grants.lock().unwrap_or_else(PoisonError::into_inner);
        grants.retain(|_, pending| pending.expires_at > now);
        grants.insert(
            grant,
            Grant {
                client_id: authorization.client_id,
                name: authorization.name,
                redirect_uri: authorization.redirect_uri,
                challenge: authorization.challenge,
                resource: authorization.resource,
                access,
                revocations,
                expires_at: now + GRANT_TTL_MILLIS,
            },
        );
        Ok(answer)
    }

    pub(crate) fn deny(&self, authorization: &Authorization) -> String {
        redirect_with(
            &authorization.redirect_uri,
            &[
                ("error", Some("access_denied")),
                ("state", authorization.state.as_deref()),
                ("iss", Some(&authorization.issuer)),
            ],
        )
    }

    pub(crate) async fn exchange(
        &self,
        parts: &Parts,
        urls: &Urls,
        request: TokenRequest,
    ) -> Result<TokenAnswer, Refusal> {
        if request.grant_type.as_deref() != Some("authorization_code") {
            return Err(refusal(
                "unsupported_grant_type",
                "Only authorization_code is supported.",
            ));
        }
        let filled = |value: Option<String>| value.filter(|value| !value.is_empty());
        let (Some(code), Some(redirect_uri), Some(client_id), Some(verifier)) = (
            filled(request.code),
            filled(request.redirect_uri),
            filled(request.client_id),
            filled(request.code_verifier),
        ) else {
            return Err(refusal(
                "invalid_request",
                "code, redirect_uri, client_id and code_verifier are required.",
            ));
        };
        if self.client(&client_id).is_none() {
            return Err(refusal("invalid_client", "The client is unknown."));
        }
        // Whoever shows a grant spends it, also when a check below fails.
        let grant = {
            let mut grants = self.grants.lock().unwrap_or_else(PoisonError::into_inner);
            grants.remove(&code)
        };
        let invalid = || {
            refusal(
                "invalid_grant",
                "The authorization code is invalid or expired.",
            )
        };
        let grant = grant
            .filter(|grant| {
                grant.expires_at > self.now()
                    && grant.client_id == client_id
                    && grant.redirect_uri == redirect_uri
                    && grant.resource == urls.resource
                    && is_resource(urls, request.resource.as_deref())
                    && proves(&verifier, &grant.challenge)
            })
            .ok_or_else(invalid)?;
        let sessions = self.sessions.get();
        let issued = sessions
            .issue(parts, &grant.name, grant.access, grant.revocations)
            .await
            .map_err(|refused| match refused {
                LinkRefused::Credential => invalid(),
                LinkRefused::Internal => {
                    refusal("invalid_grant", "The session could not be issued.")
                }
            })?;
        Ok(TokenAnswer {
            access_token: issued.token,
            token_type: "Bearer",
            expires_in: (issued.expires_at.millis() - self.now()).max(0) / 1000,
            scope: scope_of(grant.access),
        })
    }
}
