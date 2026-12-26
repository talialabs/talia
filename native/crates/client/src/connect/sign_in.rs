//! The sign-in at the account service: OAuth with PKCE, by the browser of this computer or by a
//! code typed in on any other device, and a token that is renewed. The server does the same
//! (`crates/talia-connect/src/sign_in.rs`; upstream: `apps/server/src/cloud/CliTokenManager.ts`).
//!
//! The browser comes back to a port of this computer that any program here could ask. What does not
//! carry this attempt's own `state` is turned down and ends nothing, and the code is worth nothing
//! without the verifier, which never leaves this process before the exchange.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper::header::{CACHE_CONTROL, CONTENT_TYPE, HeaderValue, REFERRER_POLICY};
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};
use tokio::net::TcpListener;
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinSet;

use super::web::{Answer, By, NoAnswer, Sent, ask};
use super::{Place, World};
use crate::time::Millis;
use crate::transport::Trust;

/// Where the browser comes back to. The service's OAuth application names it.
pub(super) const CALLBACK_PORT: u16 = 34338;
const SCOPES: &str = "openid profile email offline_access";
const BY_CODE: &str = "urn:ietf:params:oauth:grant-type:device_code";
/// How long the browser may take.
const APPROVAL: Duration = Duration::from_mins(10);
/// RFC 8628, 3.2 and 3.5: the pause between two questions, and what it grows by.
const PAUSE: Duration = Duration::from_secs(5);
/// A sentence of the sign-in service is not shown beyond this.
const LONGEST_REASON: usize = 200;

/// What a person has to do now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Nothing yet.
    Starting,
    /// Their browser shows this address.
    Browser { address: String },
    /// They open the address on any device and type the code.
    Code {
        address: String,
        code: String,
        /// How long the code is good.
        minutes: u64,
    },
    /// Nothing more: the service is asked for the sign-in.
    Finishing,
}

#[derive(Debug, thiserror::Error)]
pub(super) enum Failure {
    #[error("Nobody approved the sign-in in time. Try again.")]
    Late,
    #[error("The sign-in was denied.")]
    Denied,
    #[error("The sign-in service could not be reached. Check your network.")]
    Unreachable,
    #[error("The sign-in service did not answer in time. Try again.")]
    Silent,
    #[error("The sign-in service refused: {0}")]
    Refused(String),
    #[error("The sign-in service gave an answer that talia cannot read.")]
    Unreadable,
    /// The service no longer takes the token that renews.
    #[error("Your Talia Connect sign-in has ended. Sign in again.")]
    Ended,
}

impl From<NoAnswer> for Failure {
    fn from(error: NoAnswer) -> Self {
        match error {
            NoAnswer::Unreachable(_) => Self::Unreachable,
            NoAnswer::Silent => Self::Silent,
        }
    }
}

/// What the account is opened with. Nothing shows it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Tokens {
    pub(super) access: String,
    /// Good once: whoever renews gets the next one.
    pub(super) refresh: String,
    pub(super) expires_at: Millis,
}

/// Who signed in, in the words of the service. Nothing is decided by it there: that goes by the
/// access token.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Who {
    pub(crate) user: Option<String>,
    /// For people to read.
    pub(crate) identity: Option<String>,
}

#[derive(Deserialize)]
struct Granted {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    id_token: Option<String>,
    expires_in: f64,
}

#[derive(Deserialize)]
struct Failed {
    error: String,
    #[serde(default)]
    error_description: Option<String>,
}

#[derive(Deserialize)]
struct Code {
    device_code: String,
    user_code: String,
    verification_uri: String,
    #[serde(default)]
    verification_uri_complete: Option<String>,
    expires_in: f64,
    #[serde(default)]
    interval: Option<f64>,
}

fn seconds(number: f64) -> Duration {
    Duration::try_from_secs_f64(number).unwrap_or_default()
}

fn who(id_token: &str) -> Option<Who> {
    let claims = URL_SAFE_NO_PAD.decode(id_token.split('.').nth(1)?).ok()?;
    let claims: Map<String, Value> = serde_json::from_slice(&claims).ok()?;
    let text = |name| claims.get(name)?.as_str().filter(|value| !value.is_empty());
    let mut names = ["email", "preferred_username", "sub"].into_iter();
    Some(Who {
        identity: names.find_map(text).map(str::to_owned),
        user: text("sub").map(str::to_owned),
    })
}

fn refused(answer: &Answer) -> Failure {
    let said = answer.json::<Failed>();
    let said = said.map(|failed| failed.error_description.unwrap_or(failed.error));
    let said = said.map(|said| crate::one_line(&said));
    let status = answer.status;
    Failure::Refused(match said {
        Some(said) if said.chars().count() <= LONGEST_REASON => format!("{said} (HTTP {status})"),
        _ => format!("HTTP {status}"),
    })
}

/// What the service says after a question about the code: ask again after this long, or how it
/// ended. While the code is good, a lost answer only means to ask later.
fn waits(answer: &Result<Answer, NoAnswer>, pause: Duration) -> Result<Duration, Failure> {
    let answer = match answer {
        Ok(answer) if answer.status < 500 => answer,
        _ => return Ok(pause + PAUSE),
    };
    let failed: Failed = answer.json().ok_or_else(|| refused(answer))?;
    match failed.error.as_str() {
        "authorization_pending" => Ok(pause),
        "slow_down" => Ok(pause + PAUSE),
        "expired_token" => Err(Failure::Late),
        "access_denied" => Err(Failure::Denied),
        _ => Err(refused(answer)),
    }
}

/// The browser's way back.
fn come_back(
    request: &Request<Incoming>,
    state: &str,
    codes: &mpsc::UnboundedSender<String>,
) -> Response<Full<Bytes>> {
    let query = request.uri().query().unwrap_or_default();
    let value = |wanted: &str| {
        let mut pairs = url::form_urlencoded::parse(query.as_bytes());
        let found = pairs.find(|(name, _)| name == wanted);
        found.map(|(_, value)| value)
    };
    let ours = request.method() == Method::GET && request.uri().path() == "/callback";
    let code = value("code")
        .filter(|code| ours && !code.is_empty() && value("state").as_deref() == Some(state));
    let (status, kind, body) = if let Some(code) = code {
        let _ = codes.send(code.into_owned());
        let page = include_str!("signed-in.html");
        (StatusCode::OK, "text/html; charset=utf-8", page)
    } else {
        let why = "Invalid Talia Connect authorization callback.";
        (StatusCode::BAD_REQUEST, "text/plain; charset=utf-8", why)
    };
    let mut response = Response::new(Full::from(body));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(kind));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    response
}

/// Answers the browser until it is dropped.
async fn listen(listener: TcpListener, state: String, codes: mpsc::UnboundedSender<String>) {
    let state: Arc<str> = state.into();
    let mut open = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else {
                    // Such as too many open files: not again at once.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                };
                let (state, codes) = (Arc::clone(&state), codes.clone());
                open.spawn(async move {
                    let answer = service_fn(move |request| {
                        let answer = come_back(&request, &state, &codes);
                        async move { Ok::<_, Infallible>(answer) }
                    });
                    let serving = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), answer);
                    let _ = serving.await;
                });
            }
            Some(_) = open.join_next() => {}
        }
    }
}

/// Opens a page in the browser of this computer; false when there is none. It may take its time.
pub(super) type Browse = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// Asks the sign-in service.
#[derive(Clone)]
pub(super) struct Asker {
    pub(super) place: Place,
    pub(super) trust: Trust,
    pub(super) world: World,
    /// [`CALLBACK_PORT`], or a test's own.
    pub(super) port: u16,
}

impl Asker {
    async fn ask(&self, what: &str, fields: &[(&str, &str)]) -> Result<Answer, NoAnswer> {
        let address = format!("{}/oauth/{what}", self.place.sign_in);
        let form = Sent::Form(fields);
        ask(&self.trust, Method::POST, &address, By::Nobody, form).await
    }

    /// What was granted. A renewal says less than a sign-in: what it leaves out stays as `before`.
    fn granted(&self, answer: &Answer, before: Option<&Tokens>) -> Result<(Tokens, Who), Failure> {
        let granted: Granted = answer.json().ok_or(Failure::Unreadable)?;
        let lasts = i64::try_from(seconds(granted.expires_in).as_millis()).unwrap_or(i64::MAX);
        let tokens = Tokens {
            access: granted.access_token,
            refresh: { granted.refresh_token }
                .or_else(|| before.map(|before| before.refresh.clone()))
                .unwrap_or_default(),
            expires_at: self.world.now().saturating_add(lasts),
        };
        let who = granted.id_token.as_deref().and_then(who);
        Ok((tokens, who.unwrap_or_default()))
    }

    fn finish(&self, answer: &Answer) -> Result<(Tokens, Who), Failure> {
        if answer.is_yes() {
            self.granted(answer, None)
        } else {
            Err(refused(answer))
        }
    }

    pub(super) async fn renew(&self, before: &Tokens) -> Result<Tokens, Failure> {
        if before.refresh.is_empty() {
            return Err(Failure::Ended);
        }
        let fields = [
            ("grant_type", "refresh_token"),
            ("refresh_token", before.refresh.as_str()),
            ("client_id", self.place.client.as_str()),
        ];
        let answer = self.ask("token", &fields).await?;
        if answer.is_yes() {
            return Ok(self.granted(&answer, Some(before))?.0);
        }
        // Only this says that the token is over (RFC 6749, 5.2). Anything else may be a page in
        // between, or a fault of the service's that is mended later.
        let ended = answer.status < 500 && { answer.json::<Failed>() }
            .is_some_and(|failed| failed.error == "invalid_grant");
        Err(if ended {
            Failure::Ended
        } else {
            refused(&answer)
        })
    }

    /// By the browser of this computer. When that cannot be, or the person says so (`elsewhere`),
    /// by a code.
    pub(super) async fn sign_in(
        &self,
        browse: Browse,
        elsewhere: &Notify,
        say: &(dyn Fn(Step) + Send + Sync),
    ) -> Result<(Tokens, Who), Failure> {
        let Ok(listener) = TcpListener::bind(("127.0.0.1", self.port)).await else {
            return self.by_code(say).await;
        };
        let port = { listener.local_addr() }.map_or(self.port, |address| address.port());
        let verifier = self.world.word(32);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier));
        let state = self.world.word(16);
        // The page signs the person in first: the service's own page for that loses what is asked
        // for on the way. After the `#`, which no server is sent.
        let asked = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("state", &state)
            .append_pair("challenge", &challenge)
            .append_pair("port", &port.to_string())
            .finish();
        let address = format!("{}/connect#{asked}", self.place.page);

        let (codes, mut came) = mpsc::unbounded_channel();
        // It ends, and with it whatever is still open, when this is dropped.
        let mut listening = JoinSet::new();
        listening.spawn(listen(listener, state, codes));
        say(Step::Browser {
            address: address.clone(),
        });
        let opened = tokio::task::spawn_blocking(move || browse(&address));
        let came = tokio::time::timeout(APPROVAL, async {
            let mut opened = Some(opened);
            loop {
                let opening = async {
                    match &mut opened {
                        Some(opening) => opening.await.unwrap_or(false),
                        None => std::future::pending().await,
                    }
                };
                tokio::select! {
                    code = came.recv() => return code,
                    () = elsewhere.notified() => return None,
                    worked = opening => {
                        opened = None;
                        if !worked {
                            return None;
                        }
                    }
                }
            }
        });
        let Some(code) = came.await.map_err(|_| Failure::Late)? else {
            drop(listening);
            return self.by_code(say).await;
        };
        say(Step::Finishing);
        let back = format!("http://127.0.0.1:{port}/callback");
        let fields = [
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", back.as_str()),
            ("client_id", self.place.client.as_str()),
            ("code_verifier", verifier.as_str()),
        ];
        let answer = self.ask("token", &fields).await?;
        self.finish(&answer)
    }

    /// By a code that is typed in on any device (RFC 8628).
    async fn by_code(&self, say: &(dyn Fn(Step) + Send + Sync)) -> Result<(Tokens, Who), Failure> {
        say(Step::Starting);
        let client = self.place.client.as_str();
        let fields = [("client_id", client), ("scope", SCOPES)];
        let answer = self.ask("device_authorization", &fields).await?;
        if !answer.is_yes() {
            return Err(refused(&answer));
        }
        let code: Code = answer.json().ok_or(Failure::Unreadable)?;
        let address = { code.verification_uri_complete }.unwrap_or(code.verification_uri);
        // It is opened by a press.
        let is_page = url::Url::parse(&address)
            .is_ok_and(|address| matches!(address.scheme(), "https" | "http"));
        if !is_page {
            return Err(Failure::Unreadable);
        }
        let lasts = seconds(code.expires_in);
        say(Step::Code {
            address,
            code: code.user_code,
            minutes: lasts.as_secs().div_ceil(60).max(1),
        });
        let fields = [
            ("grant_type", BY_CODE),
            ("device_code", code.device_code.as_str()),
            ("client_id", client),
        ];
        let polled = async {
            let mut pause = code.interval.map_or(PAUSE, seconds);
            loop {
                tokio::time::sleep(pause).await;
                let answer = self.ask("token", &fields).await;
                match answer {
                    Ok(answer) if answer.is_yes() => return Ok::<_, Failure>(answer),
                    answer => pause = waits(&answer, pause)?,
                }
            }
        };
        let answer = tokio::time::timeout(lasts, polled).await;
        self.finish(&answer.unwrap_or(Err(Failure::Late))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn says(status: u16, body: &str) -> Result<Answer, NoAnswer> {
        Ok(Answer {
            status,
            body: Bytes::copy_from_slice(body.as_bytes()),
        })
    }

    #[test]
    fn a_code_is_asked_about_until_the_service_says_how_it_ended() {
        let long = Duration::from_secs(10);
        let after = |answer| waits(&answer, PAUSE).ok();
        let pending = r#"{"error":"authorization_pending"}"#;
        assert_eq!(after(says(400, pending)), Some(PAUSE));
        assert_eq!(after(says(400, r#"{"error":"slow_down"}"#)), Some(long));
        assert_eq!(after(says(503, "<html>")), Some(long));
        assert_eq!(after(Err(NoAnswer::Silent)), Some(long));
        let ended = |body| {
            waits(&says(400, body), PAUSE)
                .expect_err("the end")
                .to_string()
        };
        assert!(ended(r#"{"error":"expired_token"}"#).starts_with("Nobody approved"));
        assert_eq!(
            ended(r#"{"error":"access_denied"}"#),
            "The sign-in was denied."
        );
        let odd = r#"{"error":"invalid_client","error_description":"No\n such client"}"#;
        let words = "The sign-in service refused: No such client (HTTP 400)";
        assert_eq!(ended(odd), words);
        let long = format!(r#"{{"error":"{}"}}"#, "x".repeat(300));
        assert_eq!(ended(&long), "The sign-in service refused: HTTP 400");
    }

    #[test]
    fn a_person_is_named_as_the_service_names_them() {
        let token = |claims: &str| format!("x.{}.y", URL_SAFE_NO_PAD.encode(claims));
        let named = who(&token(r#"{"sub":"user_1","email":"a@example.org"}"#)).expect("claims");
        assert_eq!(named.user.as_deref(), Some("user_1"));
        assert_eq!(named.identity.as_deref(), Some("a@example.org"));
        let named = who(&token(r#"{"sub":"user_1","email":""}"#)).expect("claims");
        assert_eq!(named.identity.as_deref(), Some("user_1"));
        assert_eq!(who("no token"), None);
    }
}
