//! The sign-in at the account service: OAuth with PKCE by the browser of this computer, and a token
//! that is renewed. The server does the same (`crates/talia-connect/src/sign_in.rs`; upstream:
//! `apps/server/src/cloud/CliTokenManager.ts`).
//!
//! Unlike the server there is no code to type on another device: this sign-in opens every machine
//! of the account, and whoever talked a person into typing such a code would have them all.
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
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use super::web::{Answer, By, NoAnswer, Sent, ask};
use super::{Place, World};
use crate::failure::{Class, Hop, Stop};
use crate::internet::Witness;
use crate::store::connect::Trouble;
use crate::time::Millis;
use crate::transport::Trust;

/// Where the browser comes back to: the first of these that is free. The service's OAuth
/// application names them, and no other.
pub(super) const CALLBACK_PORTS: &[u16] = &[34338, 34339, 34340];
/// How long the browser may take.
const APPROVAL: Duration = Duration::from_mins(10);
/// A sentence of the sign-in service is not shown beyond this.
const LONGEST_REASON: usize = 200;

/// What a person has to do now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Nothing yet.
    Starting,
    /// Their browser shows this address.
    Browser {
        address: String,
        /// False when no browser could be opened: they copy the address into one of this computer.
        opened: bool,
    },
    /// Nothing more: the service is asked for the sign-in.
    Finishing,
}

#[derive(Debug, thiserror::Error)]
pub(super) enum Failure {
    #[error("Nobody approved the sign-in in time. Try again.")]
    Late,
    /// The person said so.
    #[error("The sign-in was not allowed.")]
    Denied,
    /// Of [`CALLBACK_PORTS`].
    #[error(
        "Other programs use the ports 34338, 34339 and 34340 of this computer, and the browser comes back to one of them. Close one of these programs and try again."
    )]
    NoPort,
    #[error("The sign-in could not be kept on this computer: {0}")]
    Unkept(#[from] Trouble),
    #[error("The sign-in service could not be reached. Check your network.")]
    Unreachable,
    #[error("The sign-in service did not answer in time. Try again.")]
    Silent,
    #[error("{0}")]
    Proxy(String),
    #[error("The sign-in service refused: {0}")]
    Refused(String),
    /// It says nothing about what it was asked.
    #[error("The sign-in service has a problem: {0}. Try again.")]
    Failing(String),
    #[error("The sign-in service gave an answer that talia cannot read.")]
    Unreadable,
    /// The service no longer takes the token that renews.
    #[error("Your Talia Connect sign-in has ended. Sign in again.")]
    Ended,
}

impl Failure {
    /// Where, when it was the account's token that did not come. The sign-in service counts as a
    /// part of Talia Connect.
    pub(super) fn stop(&self) -> Stop {
        let service = Stop::at(Hop::Service);
        match self {
            Self::Unreachable | Self::Silent => service.class(Class::Unreachable),
            Self::Proxy(_) => Stop::by_a_proxy(),
            Self::Refused(_) | Self::Failing(_) | Self::Unreadable => service,
            Self::Ended => service.class(Class::Authentication),
            Self::Late | Self::Denied | Self::NoPort | Self::Unkept(_) => Stop::at(Hop::Device),
        }
    }

    /// Whether the sign-in service does not answer, or is itself broken.
    pub(super) fn is_outage(&self) -> bool {
        matches!(
            self,
            Self::Unreachable | Self::Silent | Self::Proxy(_) | Self::Failing(_)
        )
    }
}

impl From<NoAnswer> for Failure {
    fn from(error: NoAnswer) -> Self {
        match error {
            NoAnswer::Unreachable(_) => Self::Unreachable,
            NoAnswer::Silent => Self::Silent,
            NoAnswer::Proxy(why) => Self::Proxy(why),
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

fn seconds(number: f64) -> Duration {
    Duration::try_from_secs_f64(number).unwrap_or_default()
}

fn who(id_token: &str) -> Option<Who> {
    let claims = URL_SAFE_NO_PAD.decode(id_token.split('.').nth(1)?).ok()?;
    let claims: Map<String, Value> = serde_json::from_slice(&claims).ok()?;
    let text = |name| claims.get(name)?.as_str().filter(|value| !value.is_empty());
    let mut names = ["email", "preferred_username", "sub"].into_iter();
    Some(Who {
        identity: names.find_map(text).map(crate::one_line),
        user: text("sub").map(str::to_owned),
    })
}

fn refused(answer: &Answer) -> Failure {
    let said = answer.json::<Failed>();
    let said = said.map(|failed| failed.error_description.unwrap_or(failed.error));
    let said = said.map(|said| crate::one_line(&said));
    let status = answer.status;
    if status >= 500 || status == 429 {
        return Failure::Failing(format!("HTTP {status}"));
    }
    Failure::Refused(match said {
        Some(said) if said.chars().count() <= LONGEST_REASON => format!("{said} (HTTP {status})"),
        _ => format!("HTTP {status}"),
    })
}

/// What the browser says of a person who does not allow it (RFC 6749, 4.1.2.1).
fn not_allowed(error: &str) -> Failure {
    let word = |byte: u8| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte);
    if error == "access_denied" {
        Failure::Denied
    } else if error.len() <= 64 && error.bytes().all(word) {
        Failure::Refused(error.to_owned())
    } else {
        Failure::Unreadable
    }
}

/// What the browser came back with.
struct Came {
    /// For the sign-in service.
    code: String,
    /// The page's own, for the account service ([`behind`]).
    app_code: Option<String>,
}

/// What the page put behind this attempt's own part of `state`, which has to be there whole. It is
/// left out when it is not of the kind that the page writes: the sign-in goes on without.
fn behind(state: &str, own: &str) -> Option<Option<String>> {
    let rest = state.strip_prefix(own)?;
    if rest.is_empty() {
        return Some(None);
    }
    let code = rest.strip_prefix('.')?;
    let letter = |byte: u8| byte.is_ascii_alphanumeric() || b"-_".contains(&byte);
    let right = (1..=128).contains(&code.len()) && code.bytes().all(letter);
    Some(right.then(|| code.to_owned()))
}

/// The browser's way back, with the code or with why there is none.
fn come_back(
    request: &Request<Incoming>,
    state: &str,
    codes: &mpsc::UnboundedSender<Result<Came, Failure>>,
) -> Response<Full<Bytes>> {
    let query = request.uri().query().unwrap_or_default();
    let value = |wanted: &str| {
        let mut pairs = url::form_urlencoded::parse(query.as_bytes());
        let found = pairs.find(|(name, _)| name == wanted);
        found.map(|(_, value)| value)
    };
    let app_code = value("state").and_then(|said| behind(&said, state));
    let ours = request.method() == Method::GET
        && request.uri().path() == "/callback"
        && app_code.is_some();
    let given = |name| value(name).filter(|value| ours && !value.is_empty());
    const PAGE: &str = "text/html; charset=utf-8";
    let (status, kind, body) = if let Some(code) = given("code") {
        let _ = codes.send(Ok(Came {
            code: code.into_owned(),
            app_code: app_code.flatten(),
        }));
        (StatusCode::OK, PAGE, include_str!("signed-in.html"))
    } else if let Some(error) = given("error") {
        let _ = codes.send(Err(not_allowed(&error)));
        (StatusCode::OK, PAGE, include_str!("not-signed-in.html"))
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
async fn listen(
    listener: TcpListener,
    state: String,
    codes: mpsc::UnboundedSender<Result<Came, Failure>>,
) {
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
    /// [`CALLBACK_PORTS`], or a test's own.
    pub(super) ports: Vec<u16>,
}

impl Asker {
    /// For what goes to the service and its sign-in, and to no machine.
    pub(super) fn trust(&self) -> Trust {
        let witness = self.place.is_talias().then_some(Witness::Connect);
        self.trust.asking(witness)
    }

    async fn ask(&self, what: &str, fields: &[(&str, &str)]) -> Result<Answer, NoAnswer> {
        let address = format!("{}/oauth/{what}", self.place.sign_in);
        let form = Sent::Form(fields);
        ask(&self.trust(), Method::POST, &address, By::Nobody, form).await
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

    /// Tells the service that nobody renews with this any more (RFC 7009). It may not hear it.
    pub(super) async fn revoke(&self, refresh: &str) {
        let fields = [
            ("token", refresh),
            ("token_type_hint", "refresh_token"),
            ("client_id", self.place.client.as_str()),
        ];
        let _ = self.ask("token/revoke", &fields).await;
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

    /// A listener on the first port that is free, and which that is.
    async fn way_back(&self) -> Result<(TcpListener, u16), Failure> {
        for port in &self.ports {
            if let Ok(listener) = TcpListener::bind(("127.0.0.1", *port)).await
                && let Ok(address) = listener.local_addr()
            {
                return Ok((listener, address.port()));
            }
        }
        Err(Failure::NoPort)
    }

    /// By the browser of this computer. `another`: the page waits, says who is signed in in the
    /// browser and offers another account. Without it whoever is signed in there is sent straight on.
    /// `key` is the name of this device's key: the page has the service confirm it, and what the
    /// app shows for that comes back as the third value. A page from before gives none.
    pub(super) async fn sign_in(
        &self,
        another: bool,
        key: Option<&str>,
        browse: Browse,
        say: &(dyn Fn(Step) + Send + Sync),
    ) -> Result<(Tokens, Who, Option<String>), Failure> {
        let (listener, port) = self.way_back().await?;
        let verifier = self.world.word(32);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier));
        let state = self.world.word(16);
        // The page signs the person in first: the service's own page for that loses what is asked
        // for on the way. After the `#`, which no server is sent.
        // In a block: the serializer may not live over an await.
        let asked = {
            let mut asked = url::form_urlencoded::Serializer::new(String::new());
            asked
                .append_pair("state", &state)
                .append_pair("challenge", &challenge)
                .append_pair("port", &port.to_string());
            if let Some(key) = key {
                asked.append_pair("key", key);
            }
            asked
                // Which of the two sign-ins: the page knows what the app is called there.
                .append_pair("client", "app");
            if another {
                asked.append_pair("choose", "1");
            }
            asked.finish()
        };
        let address = format!("{}/connect#{asked}", self.place.page);

        let (codes, mut came) = mpsc::unbounded_channel();
        // It ends, and with it whatever is still open, when this is dropped.
        let mut listening = JoinSet::new();
        listening.spawn(listen(listener, state, codes));
        let shows = |opened| Step::Browser {
            address: address.clone(),
            opened,
        };
        say(shows(true));
        let page = address.clone();
        let opened = tokio::task::spawn_blocking(move || browse(&page));
        let came = tokio::time::timeout(APPROVAL, async {
            tokio::select! {
                biased;
                code = came.recv() => return code,
                opened = opened => if !opened.unwrap_or(false) {
                    say(shows(false));
                },
            }
            came.recv().await
        });
        let came = came.await.ok().flatten().ok_or(Failure::Late)?;
        // Also with a no: the browser has nothing more to do.
        say(Step::Finishing);
        let Came { code, app_code } = came?;
        let back = format!("http://127.0.0.1:{port}/callback");
        let fields = [
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", back.as_str()),
            ("client_id", self.place.client.as_str()),
            ("code_verifier", verifier.as_str()),
        ];
        let answer = self.ask("token", &fields).await?;
        if answer.is_yes() {
            let (tokens, who) = self.granted(&answer, None)?;
            Ok((tokens, who, app_code))
        } else {
            Err(refused(&answer))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_s_own_part_of_the_state_has_to_be_there_whole() {
        let long = format!("own-1.{}", "x".repeat(129));
        let code = |state| behind(state, "own-1");
        assert_eq!(code("own-1"), Some(None));
        assert_eq!(code("own-1.Code_2-x"), Some(Some("Code_2-x".to_owned())));
        for odd in ["own-1.", "own-1.a b", "own-1.a.b", "own-1.%"] {
            assert_eq!(code(odd), Some(None), "{odd}");
        }
        assert_eq!(code(&long), Some(None));
        for wrong in [
            "",
            "own-",
            "own-2",
            "own-1x",
            "own-1x.code",
            "x.own-1",
            ".code",
        ] {
            assert_eq!(code(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn a_refusal_is_said_in_one_short_line() {
        let words = |body: &str| {
            let body = Bytes::copy_from_slice(body.as_bytes());
            refused(&Answer { status: 400, body }).to_string()
        };
        let odd = r#"{"error":"invalid_client","error_description":"No\n such client"}"#;
        assert_eq!(
            words(odd),
            "The sign-in service refused: No such client (HTTP 400)"
        );
        let long = format!(r#"{{"error":"{}"}}"#, "x".repeat(300));
        assert_eq!(words(&long), "The sign-in service refused: HTTP 400");
        assert_eq!(words("<html>"), "The sign-in service refused: HTTP 400");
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
