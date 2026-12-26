//! The machine's sign-in at the account service. Upstream:
//! `cloud/CliTokenManager.ts`: OAuth with PKCE, by a browser on this machine or
//! by a code typed in on any other device, and a token that is renewed.

use std::future::IntoFuture as _;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::Request;
use axum::http::HeaderValue;
use axum::http::header::{CACHE_CONTROL, REFERRER_POLICY};
use axum::response::{Html, IntoResponse as _, Response};
use axum::routing::get;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hyper::{Method, StatusCode};
use serde::Deserialize;
use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};
use talia_kernel::Env;
use talia_prims::{DateTimeUtc, Random, timeout};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

use crate::files::{FileError, Files, SignedIn};
use crate::place::Place;
use crate::web::{Answer, NoAnswer, Sent, Web};

/// Where the browser comes back to. The service's OAuth application names it.
pub const CALLBACK_PORT: u16 = 34338;
const SCOPES: &str = "openid profile email offline_access";
const BY_CODE: &str = "urn:ietf:params:oauth:grant-type:device_code";
/// How long the browser may take.
const APPROVAL: Duration = Duration::from_mins(10);
const PATIENCE: Duration = Duration::from_secs(10);
/// A token this close to its end is renewed first, in milliseconds.
const EARLY: i64 = 5 * 60 * 1000;
/// RFC 8628, 3.2 and 3.5: the pause between two questions, and what it grows by.
const PAUSE: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum SignInError {
    #[error("Nobody approved the sign-in in time. Start again with `talia connect login`.")]
    Late,
    #[error("The sign-in was denied in the browser.")]
    Denied,
    #[error(
        "The browser could not come back to this machine: 127.0.0.1:{port} cannot be listened on \
         ({source}). `talia connect login --headless` signs in without it."
    )]
    Port { port: u16, source: std::io::Error },
    #[error("The sign-in service: {0}")]
    NoAnswer(#[from] NoAnswer),
    #[error("The sign-in service refused: {0}")]
    Refused(String),
    #[error("The sign-in service gave an answer that talia cannot read.")]
    Unreadable,
    /// The service no longer takes the token that renews.
    #[error("This machine is signed out{0}. Run `talia connect login`.")]
    Ended(String),
    #[error(transparent)]
    File(#[from] FileError),
    #[error("The work was given up: {0}")]
    GivenUp(#[from] tokio::task::JoinError),
}

/// What a person sees and does while they sign in.
pub struct Screen<'a> {
    pub say: &'a (dyn Fn(&str) + Send + Sync),
    /// Opens a page here; false when there is no browser.
    pub browse: &'a (dyn Fn(&str) -> bool + Send + Sync),
    /// The lines that are typed.
    pub lines: &'a mut mpsc::UnboundedReceiver<String>,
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

/// Who signed in, in the words of the service. Nothing is decided by it there:
/// that goes by the access token.
#[derive(Default)]
struct Who {
    /// For people to read.
    identity: Option<String>,
    user: Option<String>,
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

fn is_permanent(status: StatusCode) -> bool {
    status.is_client_error()
        && status != StatusCode::REQUEST_TIMEOUT
        && status != StatusCode::TOO_MANY_REQUESTS
}

/// What a refusal says, without anything that was sent.
fn refused(answer: &Answer) -> SignInError {
    let said = answer.json::<Failed>();
    let said = said.map(|failed| failed.error_description.unwrap_or(failed.error));
    let status = answer.status.as_u16();
    SignInError::Refused(match said {
        Some(said) => format!("{said} (HTTP {status})"),
        None => format!("HTTP {status}"),
    })
}

/// The browser's way back.
async fn come_back(
    request: Request,
    state: &str,
    codes: &mpsc::UnboundedSender<String>,
) -> Response {
    let query = request.uri().query().unwrap_or_default();
    let value = |wanted: &str| {
        let mut pairs = url::form_urlencoded::parse(query.as_bytes());
        pairs
            .find(|(name, _)| name == wanted)
            .map(|(_, value)| value)
    };
    let mut response = match value("code") {
        Some(code) if !code.is_empty() && value("state").as_deref() == Some(state) => {
            let _ = codes.send(code.into_owned());
            Html(include_str!("signed-in.html")).into_response()
        }
        _ => {
            let why = "Invalid Talia Connect authorization callback.";
            (StatusCode::BAD_REQUEST, why).into_response()
        }
    };
    let headers = response.headers_mut();
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    response
}

/// How a browser on this machine did.
enum Came {
    Code(String),
    /// The person wants to sign in on another device.
    Elsewhere,
}

#[derive(Clone)]
pub(crate) struct SignIn {
    pub web: Web,
    pub files: Files,
    pub env: Env,
    pub random: Arc<dyn Random>,
}

impl SignIn {
    fn now(&self) -> i64 {
        DateTimeUtc::now(self.env.clock.as_ref()).millis()
    }

    fn word(&self, bytes: usize) -> String {
        let mut word = vec![0; bytes];
        self.random.fill(&mut word);
        URL_SAFE_NO_PAD.encode(word)
    }

    async fn ask(
        &self,
        place: &Place,
        what: &str,
        fields: &[(&str, &str)],
    ) -> Result<Answer, NoAnswer> {
        let address = format!("{}/oauth/{what}", place.sign_in);
        self.web
            .ask(Method::POST, &address, None, Sent::Form(fields), PATIENCE)
            .await
    }

    /// What was granted at `place`. A renewal says less than a sign-in: what it
    /// leaves out stays as `before`.
    fn granted(
        &self,
        place: &Place,
        answer: &Answer,
        before: Option<&SignedIn>,
    ) -> Result<SignedIn, SignInError> {
        let granted: Granted = answer.json().ok_or(SignInError::Unreadable)?;
        let lasts = i64::try_from(seconds(granted.expires_in).as_millis());
        let refresh_token = granted.refresh_token;
        let who = granted.id_token.as_deref().and_then(who);
        let who = who.unwrap_or_default();
        Ok(SignedIn {
            access_token: granted.access_token,
            refresh_token: refresh_token
                .or_else(|| before.map(|before| before.refresh_token.clone()))
                .unwrap_or_default(),
            expires_at_epoch_ms: self.now().saturating_add(lasts.unwrap_or(i64::MAX)),
            identity: (who.identity).or_else(|| before.and_then(|before| before.identity.clone())),
            user: (who.user).or_else(|| before.and_then(|before| before.user.clone())),
            place: place.clone(),
        })
    }

    async fn keep(&self, signed_in: SignedIn) -> Result<SignedIn, SignInError> {
        let files = self.files.clone();
        let kept = tokio::task::spawn_blocking(move || {
            let _one = files.lock_sign_in()?;
            files.set_sign_in(&signed_in)?;
            Ok(signed_in)
        });
        kept.await?
    }

    /// The sign-in for `place`, renewed when it is near its end.
    pub(crate) async fn current(&self, place: &Place) -> Result<Option<SignedIn>, SignInError> {
        let fresh = |found: &SignedIn| found.expires_at_epoch_ms - EARLY > self.now();
        let files = self.files.clone();
        let found = tokio::task::spawn_blocking(move || files.sign_in()).await??;
        let Some(found) = found.filter(|found| found.place == *place) else {
            return Ok(None);
        };
        if fresh(&found) {
            return Ok(Some(found));
        }
        // The command and the server renew the same one, and a renewing token
        // is good once: whoever comes second reads what the first one got. In a
        // task of its own, so that no caller who gives up loses the new one.
        let (this, place) = (self.clone(), place.clone());
        tokio::spawn(async move {
            let files = this.files.clone();
            let locked = tokio::task::spawn_blocking(move || {
                let lock = files.lock_sign_in()?;
                Ok::<_, FileError>((lock, files.sign_in()?))
            });
            let (lock, found) = locked.await??;
            // It may be a sign-in at another service by now.
            let Some(found) = found.filter(|found| found.place == place) else {
                return Ok(None);
            };
            if found.expires_at_epoch_ms - EARLY > this.now() {
                return Ok(Some(found));
            }
            let renewed = this.renew(&found).await?;
            let files = this.files.clone();
            let kept = tokio::task::spawn_blocking(move || {
                files.set_sign_in(&renewed)?;
                drop(lock);
                Ok::<_, FileError>(renewed)
            });
            Ok(Some(kept.await??))
        })
        .await?
    }

    async fn renew(&self, before: &SignedIn) -> Result<SignedIn, SignInError> {
        let fields = [
            ("grant_type", "refresh_token"),
            ("refresh_token", before.refresh_token.as_str()),
            ("client_id", before.place.client.as_str()),
        ];
        let answer = self.ask(&before.place, "token", &fields).await?;
        if answer.status.is_success() {
            return self.granted(&before.place, &answer, Some(before));
        }
        if !is_permanent(answer.status) {
            return Err(refused(&answer));
        }
        let why = answer.json::<Failed>().map(|failed| failed.error);
        // Upstream names the codes it knows; anything else could be a page.
        let why = why.filter(|why| {
            why.len() < 64
                && why
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
        });
        let why = why.map_or_else(String::new, |why| format!(" ({why})"));
        Err(SignInError::Ended(why))
    }

    /// By a browser on this machine, or, if the person says so, elsewhere.
    pub(crate) async fn here(
        &self,
        place: &Place,
        port: u16,
        screen: &mut Screen<'_>,
    ) -> Result<SignedIn, SignInError> {
        let verifier = self.word(32);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier));
        let state = self.word(16);
        let listener = TcpListener::bind(("127.0.0.1", port)).await;
        let listener = listener.map_err(|source| SignInError::Port { port, source })?;
        let port = listener.local_addr().map_or(port, |address| address.port());

        // The page signs the person in first: the service's own page for that
        // loses what is asked for on the way.
        let mut asked = url::form_urlencoded::Serializer::new(String::new());
        let asked = asked
            .append_pair("state", &state)
            .append_pair("challenge", &challenge)
            .append_pair("port", &port.to_string())
            .finish();
        let address = format!("{}/connect#{asked}", place.page);
        (screen.say)(&format!(
            "Sign in to Talia Connect with a browser ON THIS MACHINE.\n\
             For a phone or any other computer type h and Enter: the address below does not \
             work there.\n\n  {address}\n\nEnter opens it here.\n"
        ));

        let (codes, mut came) = mpsc::unbounded_channel();
        let app = Router::new().route(
            "/callback",
            get(move |request: Request| {
                let (state, codes) = (state.clone(), codes.clone());
                async move { come_back(request, &state, &codes).await }
            }),
        );
        let (done, ending) = tokio::sync::oneshot::channel::<()>();
        // Ends by itself after the page of the last request was sent.
        let served = axum::serve(listener, app).with_graceful_shutdown(async {
            let _ = ending.await;
        });
        let serving = tokio::spawn(served.into_future());
        let came = timeout(self.env.clock.as_ref(), APPROVAL, async {
            let mut typing = true;
            loop {
                tokio::select! {
                    Some(code) = came.recv() => return Came::Code(code),
                    line = screen.lines.recv(), if typing => match line {
                        None => typing = false,
                        Some(line) if line.trim().eq_ignore_ascii_case("h") => {
                            return Came::Elsewhere;
                        }
                        Some(_) => if !(screen.browse)(&address) {
                            (screen.say)(
                                "No browser could be opened here. Open the address above in \
                                 one on this machine, or type h and Enter.",
                            );
                        },
                    },
                }
            }
        });
        let came = came.await;
        drop(done);
        let code = match came {
            None => {
                serving.abort();
                return Err(SignInError::Late);
            }
            Some(Came::Elsewhere) => {
                serving.abort();
                return self.elsewhere(place, screen.say).await;
            }
            Some(Came::Code(code)) => code,
        };
        let back = format!("http://127.0.0.1:{port}/callback");
        let fields = [
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", back.as_str()),
            ("client_id", place.client.as_str()),
            ("code_verifier", verifier.as_str()),
        ];
        let answer = self.ask(place, "token", &fields).await;
        // A browser can keep its connection open; the page is long there.
        serving.abort();
        self.finish(place, &answer?).await
    }

    async fn finish(&self, place: &Place, answer: &Answer) -> Result<SignedIn, SignInError> {
        if !answer.status.is_success() {
            return Err(refused(answer));
        }
        self.keep(self.granted(place, answer, None)?).await
    }

    /// By a code that is typed in on any device (RFC 8628).
    pub(crate) async fn elsewhere(
        &self,
        place: &Place,
        say: &(dyn Fn(&str) + Send + Sync),
    ) -> Result<SignedIn, SignInError> {
        let fields = [("client_id", place.client.as_str()), ("scope", SCOPES)];
        let answer = self.ask(place, "device_authorization", &fields).await?;
        if !answer.status.is_success() {
            return Err(refused(&answer));
        }
        let code: Code = answer.json().ok_or(SignInError::Unreadable)?;
        let address = code.verification_uri_complete.as_ref();
        let lasts = seconds(code.expires_in);
        say(&format!(
            "Sign in to Talia Connect\n\n\
             Open on any device:\n  {}\n\nCode: {}\n\n\
             Waiting for approval. Expires in {} min. Ctrl+C cancels.\n",
            address.unwrap_or(&code.verification_uri),
            code.user_code,
            lasts.as_secs().div_ceil(60).max(1)
        ));
        let polled = self.poll(place, &code);
        let answer = timeout(self.env.clock.as_ref(), lasts, polled).await;
        let answer = answer.unwrap_or(Err(SignInError::Late))?;
        let granted = self.granted(place, &answer, None)?;
        // At once: whoever pressed the button looks here for it.
        say("✓ Approved.");
        self.keep(granted).await
    }

    async fn poll(&self, place: &Place, code: &Code) -> Result<Answer, SignInError> {
        let mut pause = code.interval.map_or(PAUSE, seconds);
        let fields = [
            ("grant_type", BY_CODE),
            ("device_code", code.device_code.as_str()),
            ("client_id", place.client.as_str()),
        ];
        loop {
            self.env.clock.sleep(pause).await;
            // While the code is good, a lost answer only means to ask later.
            let answer = match self.ask(place, "token", &fields).await {
                Ok(answer) if !answer.status.is_server_error() => answer,
                _ => {
                    pause += PAUSE;
                    continue;
                }
            };
            if answer.status.is_success() {
                return Ok(answer);
            }
            let failed: Failed = answer.json().ok_or_else(|| refused(&answer))?;
            match failed.error.as_str() {
                "authorization_pending" => {}
                "slow_down" => pause += PAUSE,
                "expired_token" => return Err(SignInError::Late),
                "access_denied" => return Err(SignInError::Denied),
                _ => return Err(refused(&answer)),
            }
        }
    }
}
