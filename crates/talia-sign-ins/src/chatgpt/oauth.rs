//! What is asked of OpenAI's sign-in: its addresses, tokens for a code or a
//! refresh token, and whether an identity is really from it.
//!
//! No error holds what was sent or answered: both carry codes and tokens.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use hyper::header::HeaderValue;
use hyper::{Request, StatusCode};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use ring::signature::{self, RsaPublicKeyComponents, UnparsedPublicKey};
use serde::Deserialize;
use serde_json::Value;
use talia_prims::clock::timeout;
use talia_prims::{Clock, datetime};
use tokio::sync::OnceCell;
use url::form_urlencoded;

use crate::flow::{Refused, refused};

const ISSUER: &str = "https://auth.openai.com";
const RESOURCE: &str = "https://api.openai.com/v1";
/// How long the keys of the sign-in are used before they are asked for again.
const KEYS_LAST_MS: i64 = 10 * 60 * 1000;
/// For an answer without a limit of its own. Upstream waits for ever.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);
const CATALOG_TIMEOUT: Duration = Duration::from_secs(15);
const KEYS_TIMEOUT: Duration = Duration::from_secs(5);
const TOLERANCE_S: f64 = 5.0;
const MAX_ANSWER: usize = 1024 * 1024;

const UNREACHABLE: &str = "Could not reach ChatGPT sign-in. Try again.";
const UNAVAILABLE: &str = "ChatGPT sign-in is temporarily unavailable. Try again.";
const INVALID_TOKENS: &str = "ChatGPT returned an invalid token response. Sign in again.";
const NOT_ACCEPTED: &str = "ChatGPT did not accept this sign-in. Try again.";

/// Which sign-in is asked. Tests have one of their own.
#[derive(Clone)]
pub struct Place {
    pub discovery: String,
    pub resource: String,
    /// All addresses must be OpenAI's.
    pub strict: bool,
    /// A test's sign-in in OpenAI's place: all addresses must be its own, and
    /// its logins are kept apart from the real ones.
    pub stand_in: bool,
}

impl Default for Place {
    fn default() -> Self {
        Self {
            discovery: format!("{ISSUER}/.well-known/openid-configuration"),
            resource: RESOURCE.to_owned(),
            strict: true,
            stand_in: false,
        }
    }
}

impl Place {
    /// OpenAI's, or the sign-in of a test on this machine, which `address`
    /// names as `http://127.0.0.1:<port>/`. Any other address is ignored.
    #[must_use]
    pub fn named(address: Option<&str>) -> Self {
        let own = address
            .and_then(|it| url::Url::parse(it).ok())
            .filter(|url| {
                let here = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
                url.scheme() == "http" && here && url.path() == "/"
            });
        own.map_or_else(Self::default, |url| Self {
            discovery: format!("{url}.well-known/openid-configuration"),
            resource: format!("{url}v1"),
            strict: false,
            stand_in: true,
        })
    }

    /// Whether what the sign-in says of itself may be used.
    fn trusts(&self, found: &Endpoints) -> bool {
        let all = [
            Some(&found.authorization_endpoint),
            Some(&found.token_endpoint),
            Some(&found.jwks_uri),
            found.revocation_endpoint.as_ref(),
        ];
        let all_at = |whose: Option<&str>| {
            let is_there = |url: &&String| origin(url).as_deref() == whose;
            all.iter().flatten().all(is_there)
        };
        let is_openai = found.issuer == ISSUER && all_at(Some(ISSUER));
        // A stand-in may not send a code or a token on to anybody else.
        let own = origin(&self.discovery);
        let is_own = origin(&found.issuer) == own && all_at(own.as_deref());
        (!self.strict || is_openai) && (!self.stand_in || is_own)
    }
}

#[derive(Clone, Deserialize)]
pub struct Endpoints {
    pub issuer: String,
    pub authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
    revocation_endpoint: Option<String>,
}

/// `TokenResponse`. No `Debug`.
#[derive(Deserialize)]
pub struct Tokens {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub id_token: Option<String>,
    pub token_type: String,
    pub expires_in: f64,
    pub scope: String,
    #[serde(default)]
    earliest_refresh_at: Option<Value>,
}

impl Tokens {
    fn is_valid(&self) -> bool {
        let filled = |text: &Option<String>| text.as_ref().is_none_or(|text| !text.is_empty());
        !self.access_token.is_empty()
            && filled(&self.refresh_token)
            && self.expires_in > 0.0
            && self.expires_in.fract() == 0.0
            && self.expires_in.is_finite()
            && matches!(
                self.earliest_refresh_at,
                None | Some(Value::Number(_) | Value::String(_))
            )
    }

    pub fn scopes(&self) -> Vec<String> {
        self.scope.split_whitespace().map(str::to_owned).collect()
    }

    pub fn is_bearer(&self) -> bool {
        self.token_type.eq_ignore_ascii_case("bearer")
    }

    /// In milliseconds.
    pub fn earliest_refresh_at(&self) -> Option<f64> {
        match self.earliest_refresh_at.as_ref()? {
            Value::Number(seconds) => seconds.as_f64().map(|seconds| seconds * 1000.0),
            #[allow(clippy::cast_precision_loss)]
            Value::String(text) => {
                datetime::date_parse_in(text, &datetime::Zone::system()).map(|time| time as f64)
            }
            _ => None,
        }
    }
}

/// Why no tokens came.
pub enum Failure {
    /// It may work the next time.
    Transient(&'static str),
    Refused(Refused),
}

impl From<Refused> for Failure {
    fn from(error: Refused) -> Self {
        Self::Refused(error)
    }
}

/// Who signed in.
pub struct Identity {
    pub subject: String,
    pub email: Option<String>,
    pub nonce: Option<Value>,
}

struct Keys {
    keys: Vec<Value>,
    until: i64,
}

type Pool = Client<HttpsConnector<HttpConnector>, Full<Bytes>>;

/// No answer at all.
struct NoAnswer;

struct Answer {
    status: StatusCode,
    body: Vec<u8>,
}

impl Answer {
    fn is_transient(&self) -> bool {
        let status = self.status.as_u16();
        status == 408 || status == 429 || status >= 500
    }
}

pub struct OAuth {
    pub place: Place,
    clock: Arc<dyn Clock>,
    /// `None` on a machine without TLS roots.
    pool: Option<Pool>,
    endpoints: OnceCell<Endpoints>,
    keys: Mutex<Option<Arc<Keys>>>,
}

#[allow(
    deprecated,
    reason = "ring: aws-lc-rs is a C library that takes minutes to build"
)]
fn pool() -> Option<Pool> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let connector = HttpsConnectorBuilder::new()
        .with_provider_and_native_roots(provider)
        .map_err(|error| tracing::warn!(%error, "no TLS for the ChatGPT sign-in"))
        .ok()?
        .https_or_http()
        .enable_http1()
        .build();
    Some(Client::builder(TokioExecutor::new()).build(connector))
}

fn origin(url: &str) -> Option<String> {
    Some(url::Url::parse(url).ok()?.origin().ascii_serialization())
}

/// `new URLSearchParams(fields).toString()`
pub fn form(fields: &[(&str, &str)]) -> String {
    form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields)
        .finish()
}

impl OAuth {
    pub fn new(place: Place, clock: Arc<dyn Clock>) -> Self {
        Self {
            place,
            clock,
            pool: pool(),
            endpoints: OnceCell::new(),
            keys: Mutex::default(),
        }
    }

    async fn send(&self, url: &str, form: Option<String>) -> Result<Answer, NoAnswer> {
        self.send_as(None, url, form).await
    }

    /// The models that the account of `token` can use (`chatGptModels`).
    pub async fn catalog(&self, token: &str) -> Option<Value> {
        let url = format!("{}/models", self.place.resource);
        let asked = self.send_as(Some(token), &url, None);
        let answer = timeout(&*self.clock, CATALOG_TIMEOUT, asked).await?.ok()?;
        let answer = Some(answer).filter(|answer| answer.status == StatusCode::OK)?;
        serde_json::from_slice(&answer.body).ok()
    }

    async fn send_as(
        &self,
        token: Option<&str>,
        url: &str,
        form: Option<String>,
    ) -> Result<Answer, NoAnswer> {
        let pool = self.pool.as_ref().ok_or(NoAnswer)?;
        let mut request = Request::builder()
            .uri(url)
            .header("accept", "application/json");
        if let Some(token) = token {
            let value = HeaderValue::try_from(format!("Bearer {token}"));
            let mut value = value.map_err(|_| NoAnswer)?;
            value.set_sensitive(true);
            request = request.header("authorization", value);
        }
        let request = match form {
            None => request.body(Full::default()),
            Some(form) => request
                .method("POST")
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Full::new(Bytes::from(form))),
        };
        let answer = pool.request(request.map_err(|_| NoAnswer)?).await;
        let answer = answer.map_err(|_| NoAnswer)?;
        let status = answer.status();
        let body = Limited::new(answer.into_body(), MAX_ANSWER);
        let body = body.collect().await.map_err(|_| NoAnswer)?;
        Ok(Answer {
            status,
            body: body.to_bytes().to_vec(),
        })
    }

    async fn ask(&self, url: &str, form: Option<String>) -> Result<Answer, NoAnswer> {
        let answer = timeout(&*self.clock, ANSWER_TIMEOUT, self.send(url, form)).await;
        answer.unwrap_or(Err(NoAnswer))
    }

    async fn look_up(&self) -> Result<Endpoints, Failure> {
        let answer = self.ask(&self.place.discovery, None).await;
        let answer = answer.map_err(|_| Failure::Transient(UNREACHABLE))?;
        if !answer.status.is_success() {
            return Err(if answer.is_transient() {
                Failure::Transient(UNREACHABLE)
            } else {
                refused("discover", UNREACHABLE).into()
            });
        }
        let found: Endpoints = serde_json::from_slice(&answer.body)
            .map_err(|_| Failure::from(refused("discover", UNREACHABLE)))?;
        if !self.place.trusts(&found) {
            let detail = "ChatGPT sign-in configuration could not be verified.";
            return Err(refused("verify", detail).into());
        }
        Ok(found)
    }

    /// The addresses, once they are known.
    pub async fn endpoints(&self) -> Result<&Endpoints, Refused> {
        self.try_endpoints().await.map_err(|error| match error {
            Failure::Transient(detail) => refused("discover", detail),
            Failure::Refused(error) => error,
        })
    }

    async fn try_endpoints(&self) -> Result<&Endpoints, Failure> {
        self.endpoints.get_or_try_init(|| self.look_up()).await
    }

    /// Asks for tokens with a code or with a refresh token.
    pub async fn exchange(&self, fields: &[(&str, &str)]) -> Result<Tokens, Failure> {
        let endpoints = self.try_endpoints().await?;
        let answer = self
            .ask(&endpoints.token_endpoint, Some(form(fields)))
            .await;
        let answer = answer.map_err(|_| Failure::Transient(UNAVAILABLE))?;
        let failed = |detail| Err(refused("exchange", detail).into());
        let is_done = answer.status.is_success();
        let Ok(said) = serde_json::from_slice::<Value>(&answer.body) else {
            return match (answer.is_transient(), is_done) {
                (true, _) => Err(Failure::Transient(UNAVAILABLE)),
                (_, true) => failed(INVALID_TOKENS),
                _ => failed(NOT_ACCEPTED),
            };
        };
        if is_done {
            let optional = ["refresh_token", "id_token", "earliest_refresh_at"];
            if optional
                .iter()
                .any(|name| said.get(name) == Some(&Value::Null))
            {
                return failed(INVALID_TOKENS);
            }
            let tokens = serde_json::from_value::<Tokens>(said).ok();
            return match tokens.filter(Tokens::is_valid) {
                Some(tokens) => Ok(tokens),
                None => failed(INVALID_TOKENS),
            };
        }
        let Some(error) = said["error"].as_str() else {
            return if answer.is_transient() {
                Err(Failure::Transient(UNAVAILABLE))
            } else {
                failed(NOT_ACCEPTED)
            };
        };
        let grant = fields.iter().find(|(name, _)| *name == "grant_type");
        let renews = grant.is_some_and(|(_, grant)| *grant == "refresh_token");
        match error {
            "invalid_grant"
            | "invalid_refresh_token"
            | "token_expired"
            | "refresh_token_expired"
            | "refresh_token_invalidated"
            | "refresh_token_reused"
                if renews =>
            {
                Err(refused(
                    "refresh",
                    "Your ChatGPT connection expired or was disconnected. Sign in again.",
                )
                .into())
            }
            "invalid_client" => Err(refused(
                "client",
                "OpenAI rejected this app's client registration. Check the ChatGPT connection configuration.",
            )
            .into()),
            "invalid_grant" => {
                Err(refused("code-expired", "This sign-in code expired. Start again.").into())
            }
            "temporarily_unavailable" | "server_error" => Err(Failure::Transient(
                "ChatGPT could not complete sign-in. Try again.",
            )),
            "access_denied" => {
                failed("ChatGPT sign-in was declined. Sign in again when you are ready.")
            }
            _ => failed("ChatGPT could not complete sign-in. Try again."),
        }
    }

    /// Has a refresh token made worthless: whether that is certain, and whether
    /// another try makes sense.
    pub async fn revoke(&self, token: &str, client: &str) -> (bool, bool) {
        let Ok(endpoints) = self.try_endpoints().await else {
            return (false, true);
        };
        let Some(endpoint) = &endpoints.revocation_endpoint else {
            return (false, false);
        };
        let form = form(&[
            ("token", token),
            ("token_type_hint", "refresh_token"),
            ("client_id", client),
        ]);
        match self.ask(endpoint, Some(form)).await {
            Ok(answer) => (
                answer.status == StatusCode::OK,
                answer.status.as_u16() >= 500,
            ),
            Err(NoAnswer) => (false, true),
        }
    }

    async fn fetch_keys(&self, url: &str) -> Result<Arc<Keys>, Refused> {
        let failed = || refused("verify", UNREACHABLE);
        let answer = timeout(&*self.clock, KEYS_TIMEOUT, self.send(url, None)).await;
        let answer = answer.unwrap_or(Err(NoAnswer)).map_err(|_| failed())?;
        if answer.status != StatusCode::OK {
            return Err(failed());
        }
        let mut said: Value = serde_json::from_slice(&answer.body).map_err(|_| failed())?;
        let Value::Array(keys) = said["keys"].take() else {
            return Err(failed());
        };
        let keys = Arc::new(Keys {
            keys,
            until: self.clock.now_millis() + KEYS_LAST_MS,
        });
        *self.keys.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&keys));
        Ok(keys)
    }

    /// Who an ID token names, if OpenAI signed it for `audience` and it holds.
    pub async fn identity(&self, token: &str, audience: &str) -> Result<Identity, Refused> {
        let failed = || refused("verify", "The identity could not be verified.");
        let endpoints = self.endpoints().await?;
        let known = {
            let known = self.keys.lock().unwrap_or_else(PoisonError::into_inner);
            known.clone()
        };
        let known = known.filter(|keys| keys.until > self.clock.now_millis());
        let checked = known.map_or(Err(Unverified::NoKey), |keys| claims_of(token, &keys.keys));
        let claims = match checked {
            // They may have changed since.
            Err(Unverified::NoKey) => {
                let keys = self.fetch_keys(&endpoints.jwks_uri).await?;
                claims_of(token, &keys.keys)
            }
            checked => checked,
        };
        let claims = claims.map_err(|_| failed())?;
        #[allow(clippy::cast_precision_loss)]
        let now = self.clock.now_millis().div_euclid(1000) as f64;
        let holds = |claims: &Value| {
            let audiences = &claims["aud"];
            let is_for = |one: &Value| one == audience;
            claims["iss"] == endpoints.issuer
                && (is_for(audiences)
                    || audiences
                        .as_array()
                        .is_some_and(|all| all.iter().any(is_for)))
                && claims["exp"]
                    .as_f64()
                    .is_some_and(|until| now < until + TOLERANCE_S)
                && claims
                    .get("nbf")
                    .is_none_or(|from| from.as_f64().is_some_and(|from| now >= from - TOLERANCE_S))
                && claims.get("iat").is_none_or(Value::is_number)
                && claims.get("jti").is_none_or(Value::is_string)
        };
        if !holds(&claims) {
            return Err(failed());
        }
        let text = |key: &str| claims[key].as_str().map(str::to_owned);
        Ok(Identity {
            subject: text("sub").ok_or_else(failed)?,
            email: text("email"),
            nonce: claims.get("nonce").cloned(),
        })
    }
}

/// Why nothing is known of a token.
enum Unverified {
    /// It names a key that is not among those known.
    NoKey,
    Refused,
}

/// What a token says, if one of `keys` signed it.
fn claims_of(token: &str, keys: &[Value]) -> Result<Value, Unverified> {
    let signed = Signed::parse(token).ok_or(Unverified::Refused)?;
    let key = signed.key(keys)?;
    signed.claims(key).ok_or(Unverified::Refused)
}

/// A signed token, taken apart.
struct Signed {
    /// What the signature is of.
    text: String,
    algorithm: String,
    key: Option<String>,
    claims: Value,
    signature: Vec<u8>,
}

impl Signed {
    fn parse(token: &str) -> Option<Self> {
        let (text, signature) = token.rsplit_once('.')?;
        let (header, claims) = text.split_once('.')?;
        let part = |part: &str| -> Option<Value> {
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(part).ok()?).ok()
        };
        let header = part(header)?;
        // It asks for something that is not looked at here.
        if ["crit", "b64"].iter().any(|it| header.get(it).is_some()) {
            return None;
        }
        Some(Self {
            algorithm: header["alg"].as_str()?.to_owned(),
            key: header["kid"].as_str().map(str::to_owned),
            claims: part(claims)?,
            signature: URL_SAFE_NO_PAD.decode(signature).ok()?,
            text: text.to_owned(),
        })
    }

    fn key<'a>(&self, keys: &'a [Value]) -> Result<&'a Value, Unverified> {
        let (kind, curve) = match self.algorithm.as_str() {
            "RS256" => ("RSA", None),
            "ES256" => ("EC", Some("P-256")),
            _ => return Err(Unverified::Refused),
        };
        let verifies = |uses: &Value| {
            let uses = uses.as_array();
            uses.is_some_and(|uses| uses.iter().any(|it| it == "verify"))
        };
        let may = |key: &&Value| {
            key["kty"] == kind
                && key["crv"].as_str() == curve
                && key.get("alg").is_none_or(|it| *it == self.algorithm)
                && key.get("use").is_none_or(|it| it == "sig")
                && key.get("key_ops").is_none_or(verifies)
                && self.key.as_ref().is_none_or(|id| key["kid"] == **id)
        };
        let mut able = keys.iter().filter(may);
        match (able.next(), able.next()) {
            (Some(key), None) => Ok(key),
            (None, _) => Err(Unverified::NoKey),
            // It does not say which.
            _ => Err(Unverified::Refused),
        }
    }

    /// What the token says, if `key` signed it.
    fn claims(&self, key: &Value) -> Option<Value> {
        let part = |name: &str| URL_SAFE_NO_PAD.decode(key[name].as_str()?).ok();
        let text = self.text.as_bytes();
        let verified = if self.algorithm == "RS256" {
            let key = RsaPublicKeyComponents {
                n: part("n")?,
                e: part("e")?,
            };
            key.verify(
                &signature::RSA_PKCS1_2048_8192_SHA256,
                text,
                &self.signature,
            )
        } else {
            let point = [vec![4], part("x")?, part("y")?].concat();
            UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, point)
                .verify(text, &self.signature)
        };
        verified.ok().map(|()| self.claims.clone())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Endpoints, Place};

    #[test]
    fn a_stand_in_names_no_address_but_its_own() {
        let place = Place::named(Some("http://127.0.0.1:4000/"));
        let own = json!({
            "issuer": "http://127.0.0.1:4000/",
            "authorization_endpoint": "http://127.0.0.1:4000/authorize",
            "token_endpoint": "http://127.0.0.1:4000/token",
            "jwks_uri": "http://127.0.0.1:4000/keys",
            "revocation_endpoint": "http://127.0.0.1:4000/revoke",
        });
        let trusts = |found: &serde_json::Value| {
            let found: Endpoints = serde_json::from_value(found.clone()).unwrap();
            place.trusts(&found)
        };
        assert!(trusts(&own));
        for name in own.as_object().unwrap().keys() {
            for other in [
                "https://auth.openai.com/it",
                "http://127.0.0.1:4001/it",
                "http://example.test/it",
                "http://127.0.0.1:4000@example.test/it",
                "",
            ] {
                let mut found = own.clone();
                found[name] = json!(other);
                assert!(!trusts(&found), "{name} at {other}");
            }
        }
    }

    #[test]
    fn only_a_sign_in_on_this_machine_takes_openais_place() {
        let own = Place::named(Some("http://127.0.0.1:4000/"));
        assert_eq!(
            own.discovery,
            "http://127.0.0.1:4000/.well-known/openid-configuration"
        );
        assert_eq!(own.resource, "http://127.0.0.1:4000/v1");
        assert!(!own.strict && own.stand_in);
        for address in [
            "https://127.0.0.1:4000/",
            "http://example.test/",
            "http://127.0.0.1@example.test/",
            "http://localhost.example.test/",
            "http://127.0.0.1:4000/elsewhere",
            "127.0.0.1:4000",
            "",
        ] {
            let kept = Place::named(Some(address));
            assert!(kept.strict && !kept.stand_in, "{address}");
            assert_eq!(kept.discovery, Place::default().discovery, "{address}");
        }
    }
}
