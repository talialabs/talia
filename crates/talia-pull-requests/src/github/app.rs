//! Signing in with a code to the GitHub App this server is told of
//! (`GitHubAppSignIn.ts`), and the token that gives. Off unless the app's
//! client id is given. What GitHub hands out is a secret: it is kept through
//! [`SignInStore`] and sent to GitHub, nowhere else.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use hyper::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderValue, USER_AGENT};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use talia_kernel::SignInStore;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::{Credential, CredentialError, GitHub, Method, Source};

/// `APP_SIGN_IN.appName`.
pub const APP_NAME: &str = "T3 Code for GitHub";
/// The one host the app signs in to.
const APP_HOST: &str = "github.com";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// Refresh ahead of expiry, so that a token never lapses inside a request.
const REFRESH_MARGIN: i64 = 5 * 60_000;
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
const SAVE_ATTEMPTS: usize = 3;
const SAVE_PAUSE: Duration = Duration::from_millis(250);

/// Where the sign-in pages of a host are. Tests give their own.
pub type Web = Arc<dyn Fn(&str) -> String + Send + Sync>;

pub fn web_address(host: &str) -> String {
    format!("https://{host}")
}

pub struct AppConfig {
    /// The app's public client id; empty turns the sign-in off.
    pub client_id: String,
    pub store: Arc<dyn SignInStore>,
    pub web: Web,
}

/// Why a sign-in did not come about, as the wire says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignInFailure {
    pub reason: &'static str,
    pub detail: String,
}

impl SignInFailure {
    pub(crate) fn new(reason: &'static str, detail: impl Into<String>) -> Self {
        Self {
            reason,
            detail: detail.into(),
        }
    }
}

/// The code a person enters on GitHub.
#[derive(Debug)]
pub struct SignInPrompt {
    pub user_code: String,
    pub verification_uri: String,
    pub expires_at: i64,
}

/// What is saved, in upstream's shape. No `Debug`: it is all secrets.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Session {
    access_token: String,
    /// `None` when the app hands out tokens that do not expire.
    access_token_expires_at: Option<i64>,
    refresh_token: Option<String>,
    refresh_token_expires_at: Option<i64>,
}

impl Session {
    fn from_grant(now: i64, access_token: &str, answer: &Value) -> Self {
        let lasts = |field: &str| answer[field].as_i64().map(|seconds| now + seconds * 1000);
        Self {
            access_token: access_token.to_owned(),
            access_token_expires_at: lasts("expires_in"),
            refresh_token: answer["refresh_token"].as_str().map(str::to_owned),
            refresh_token_expires_at: lasts("refresh_token_expires_in"),
        }
    }

    fn saved(&self) -> String {
        talia_json::to_string(self).unwrap_or_default()
    }

    fn fresh(&self, now: i64) -> bool {
        self.access_token_expires_at
            .is_none_or(|expires| now < expires - REFRESH_MARGIN)
    }
}

type Outcome = Option<Result<(), SignInFailure>>;

/// A sign-in the server is asking GitHub about.
struct Pending {
    outcome: watch::Sender<Outcome>,
    /// Held while the sign-in is saved or given up, so that a given up one is
    /// never saved.
    gate: tokio::sync::Mutex<()>,
    stop: CancellationToken,
}

impl Pending {
    fn settle(&self, outcome: Result<(), SignInFailure>) {
        self.outcome.send_if_modified(|held| {
            let open = held.is_none();
            if open {
                *held = Some(outcome);
            }
            open
        });
    }

    async fn give_up(&self, failure: SignInFailure) {
        let _gate = self.gate.lock().await;
        self.settle(Err(failure));
        self.stop.cancel();
    }
}

pub(super) struct App {
    config: AppConfig,
    refresh: tokio::sync::Mutex<()>,
    /// Tokens GitHub refused: refreshed at the next use.
    refused: Mutex<HashSet<String>>,
    pending: Mutex<HashMap<String, Arc<Pending>>>,
}

impl App {
    pub(super) fn new(config: AppConfig) -> Self {
        Self {
            config,
            refresh: tokio::sync::Mutex::new(()),
            refused: Mutex::default(),
            pending: Mutex::default(),
        }
    }

    fn refused(&self, token: &str) -> bool {
        let refused = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        refused.contains(token)
    }

    fn pending(&self, host: &str) -> Option<Arc<Pending>> {
        let pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        pending.get(host).cloned()
    }
}

fn key(host: &str) -> String {
    talia_prims::js::trim(host).to_lowercase()
}

impl GitHub {
    /// Whether this server signs in through an app at all.
    pub fn app_enabled(&self) -> bool {
        self.0
            .app
            .get()
            .is_some_and(|app| !app.config.client_id.is_empty())
    }

    /// The app, when it signs in to `host`.
    pub(super) fn app_for(&self, host: &str) -> Option<&App> {
        let app = self.0.app.get().filter(|_| self.app_enabled())?;
        (key(host) == APP_HOST).then_some(app)
    }

    /// The saved sign-in of `host`, as text and as what it says.
    fn session(&self, host: &str) -> Option<(String, Session)> {
        let (settings, _) = self.0.credentials.settings().github();
        let saved = settings["signIns"][host].as_str()?.to_owned();
        let session = serde_json::from_str(&saved).ok()?;
        Some((saved, session))
    }

    /// The app's sign-in to `host` as a credential, whatever outranks it
    /// elsewhere.
    pub async fn app_credential(&self, host: &str) -> Result<Option<Credential>, CredentialError> {
        let token = self.app_token(host).await?;
        Ok(token.map(|token| Credential::new(&key(host), token, Source::App, None)))
    }

    /// The signed-in token for `host`, refreshed when due; `None` when nobody
    /// signed in.
    pub(super) async fn app_token(&self, host: &str) -> Result<Option<String>, CredentialError> {
        let host = key(host);
        let Some(app) = self.app_for(&host) else {
            return Ok(None);
        };
        let clock = self.clock();
        let Some((_, session)) = self.session(&host) else {
            return Ok(None);
        };
        if session.fresh(clock.now_millis()) && !app.refused(&session.access_token) {
            return Ok(Some(session.access_token));
        }
        let _one = app.refresh.lock().await;
        // Another request may have refreshed while this one waited.
        let Some((saved, session)) = self.session(&host) else {
            return Ok(None);
        };
        let now = clock.now_millis();
        let refused = app.refused(&session.access_token);
        if session.fresh(now) && !refused {
            return Ok(Some(session.access_token));
        }
        let usable = !refused
            && session
                .access_token_expires_at
                .is_none_or(|expires| now < expires);
        match self.refresh(app, &host, saved, &session).await {
            // A refresh ahead of expiry that fails leaves the valid token.
            Err(_) if usable => Ok(Some(session.access_token)),
            other => other,
        }
    }

    async fn refresh(
        &self,
        app: &App,
        host: &str,
        saved: String,
        session: &Session,
    ) -> Result<Option<String>, CredentialError> {
        let now = self.clock().now_millis();
        let forget = || {
            app.config
                .store
                .save_sign_in("github", host, None, Some(saved.clone()))
        };
        let refresh_token = session.refresh_token.as_deref().filter(|_| {
            session
                .refresh_token_expires_at
                .is_none_or(|expires| expires > now)
        });
        let Some(refresh_token) = refresh_token else {
            let _ = forget().await;
            return Ok(None);
        };
        let failed = || CredentialError::AppSession {
            host: host.to_owned(),
        };
        let form = [
            ("client_id", app.config.client_id.as_str()),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
        ];
        let answer = self
            .post_form(app, host, "/login/oauth/access_token", &form)
            .await
            .ok_or_else(failed)?;
        // Final: the app was revoked, the session lapsed, or this server's
        // client cannot refresh it.
        if matches!(
            answer["error"].as_str(),
            Some("bad_refresh_token" | "incorrect_client_credentials")
        ) {
            tracing::warn!(host, "GitHub refused the app sign-in refresh; signing out");
            let _ = forget().await;
            return Ok(None);
        }
        let access_token = answer["access_token"].as_str().ok_or_else(failed)?;
        let next = Session::from_grant(now, access_token, &answer).saved();
        // GitHub has retired the old pair, so an unsaved new one is still the
        // only token that works.
        for attempt in 0..SAVE_ATTEMPTS {
            if attempt > 0 {
                self.clock().sleep(SAVE_PAUSE).await;
            }
            let written = app
                .config
                .store
                .save_sign_in("github", host, Some(next.clone()), Some(saved.clone()))
                .await;
            if let Ok(held) = written {
                let held = held.and_then(|held| serde_json::from_str::<Session>(&held).ok());
                return Ok(held.map(|held| held.access_token));
            }
        }
        tracing::error!(host, "could not save the refreshed app sign-in");
        Ok(Some(access_token.to_owned()))
    }

    /// Notes that GitHub refused `token`, if it is the app's.
    pub(super) fn refuse_app_token(&self, host: &str, token: &str) {
        let host = key(host);
        if let Some(app) = self.app_for(&host)
            && self
                .session(&host)
                .is_some_and(|(_, session)| session.access_token == token)
        {
            let mut refused = app.refused.lock().unwrap_or_else(PoisonError::into_inner);
            refused.insert(token.to_owned());
        }
    }

    /// Posts a form to a sign-in page; `None` when that brought no answer.
    async fn post_form(
        &self,
        app: &App,
        host: &str,
        path: &str,
        form: &[(&str, &str)],
    ) -> Option<Value> {
        let url = format!("{}{path}", (app.config.web)(host));
        let body = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(form)
            .finish();
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        headers.insert(USER_AGENT, HeaderValue::from_static("talia"));
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/x-www-form-urlencoded"),
        );
        let socket = match url.starts_with("https:") {
            true => {
                let asked = || self.0.credentials.unix_socket();
                self.0.socket.get_or_init(asked).await.as_deref()
            }
            false => None,
        };
        let exchange = self.0.http.send(
            Method::POST,
            &url,
            headers,
            Some(body.into_bytes()),
            64 * 1024,
            socket,
        );
        let answer = talia_prims::timeout(self.clock().as_ref(), REQUEST_TIMEOUT, exchange)
            .await?
            .ok()?;
        if !(200..300).contains(&answer.status) {
            return None;
        }
        serde_json::from_slice(&answer.body).ok()
    }

    /// Asks GitHub for a code and waits for a person to enter it.
    pub async fn sign_in_start(&self, host: &str) -> Result<SignInPrompt, SignInFailure> {
        let host = key(host);
        if !self.app_enabled() {
            return Err(SignInFailure::new(
                "unsupported",
                format!("This server is not set up to sign in with {APP_NAME}."),
            ));
        }
        let Some(app) = self.app_for(&host) else {
            return Err(SignInFailure::new(
                "unsupported",
                format!(
                    "{APP_NAME} only signs in to {APP_HOST}. Use a token or the GitHub CLI for {host}."
                ),
            ));
        };
        let form = [("client_id", app.config.client_id.as_str())];
        let Some(code) = self
            .post_form(app, &host, "/login/device/code", &form)
            .await
        else {
            return Err(SignInFailure::new(
                "failed",
                "The server could not reach GitHub to start the sign-in.",
            ));
        };
        let (Some(device_code), Some(user_code), Some(verification_uri), Some(expires_in)) = (
            code["device_code"].as_str(),
            code["user_code"].as_str(),
            code["verification_uri"].as_str(),
            code["expires_in"].as_i64(),
        ) else {
            let detail = code["error_description"].as_str().map_or_else(
                || {
                    let why = code["error"].as_str().unwrap_or("no reason given");
                    format!("GitHub would not start the sign-in ({why}).")
                },
                str::to_owned,
            );
            return Err(SignInFailure::new("failed", detail));
        };
        let expires_at = self.clock().now_millis() + expires_in * 1000;
        let pending = Arc::new(Pending {
            outcome: watch::Sender::new(None),
            gate: tokio::sync::Mutex::new(()),
            stop: CancellationToken::new(),
        });
        let interval = code["interval"].as_u64().unwrap_or(5);
        let asking = (self.clone(), pending.clone(), device_code.to_owned());
        let asked_host = host.clone();
        tokio::spawn(async move {
            let (github, pending, device_code) = asking;
            let stop = pending.stop.clone();
            let polls = github.poll(&pending, &asked_host, &device_code, expires_at, interval);
            tokio::select! {
                () = stop.cancelled() => {}
                () = polls => {}
            }
        });
        let previous = {
            let mut held = app.pending.lock().unwrap_or_else(PoisonError::into_inner);
            held.insert(host, pending)
        };
        if let Some(previous) = previous {
            let replaced = SignInFailure::new("failed", "A newer sign-in replaced this one.");
            previous.give_up(replaced).await;
        }
        Ok(SignInPrompt {
            user_code: user_code.to_owned(),
            verification_uri: verification_uri.to_owned(),
            expires_at,
        })
    }

    async fn poll(
        &self,
        pending: &Pending,
        host: &str,
        device_code: &str,
        expires_at: i64,
        mut interval: u64,
    ) {
        let Some(app) = self.app_for(host) else {
            return;
        };
        let expired = || SignInFailure::new("expired", "The sign-in code expired. Start again.");
        loop {
            self.clock().sleep(Duration::from_secs(interval)).await;
            if self.clock().now_millis() >= expires_at {
                return pending.settle(Err(expired()));
            }
            let form = [
                ("client_id", app.config.client_id.as_str()),
                ("device_code", device_code),
                ("grant_type", DEVICE_GRANT),
            ];
            // A lost poll is asked again at the next tick.
            let Some(answer) = self
                .post_form(app, host, "/login/oauth/access_token", &form)
                .await
            else {
                continue;
            };
            if let Some(access_token) = answer["access_token"].as_str() {
                let _gate = pending.gate.lock().await;
                if pending.outcome.borrow().is_some() {
                    return;
                }
                let session =
                    Session::from_grant(self.clock().now_millis(), access_token, &answer).saved();
                let saved = app
                    .config
                    .store
                    .save_sign_in("github", host, Some(session), None)
                    .await;
                return pending.settle(match saved {
                    Ok(_) => {
                        let mut refused =
                            app.refused.lock().unwrap_or_else(PoisonError::into_inner);
                        refused.clear();
                        Ok(())
                    }
                    Err(_) => Err(SignInFailure::new(
                        "failed",
                        "The server could not save the sign-in.",
                    )),
                });
            }
            let failure = match answer["error"].as_str() {
                Some("authorization_pending") => continue,
                Some("slow_down") => {
                    interval = answer["interval"].as_u64().unwrap_or(interval + 5);
                    continue;
                }
                Some("expired_token") => expired(),
                Some("access_denied") => {
                    SignInFailure::new("denied", "The sign-in was cancelled on GitHub.")
                }
                error => SignInFailure::new(
                    "failed",
                    answer["error_description"].as_str().map_or_else(
                        || {
                            let why = error.unwrap_or("no reason given");
                            format!("GitHub refused the sign-in ({why}).")
                        },
                        str::to_owned,
                    ),
                ),
            };
            return pending.settle(Err(failure));
        }
    }

    /// Answers once the sign-in `sign_in_start` began has ended.
    pub async fn sign_in_wait(&self, host: &str) -> Result<(), SignInFailure> {
        let not_started =
            || SignInFailure::new("not-started", "No sign-in is in progress. Start again.");
        let pending = self
            .0
            .app
            .get()
            .and_then(|app| app.pending(&key(host)))
            .ok_or_else(not_started)?;
        let mut outcome = pending.outcome.subscribe();
        let ended = outcome.wait_for(Option::is_some).await;
        ended
            .ok()
            .and_then(|ended| ended.clone())
            .unwrap_or_else(|| Err(not_started()))
    }

    pub async fn sign_in_cancel(&self, host: &str) {
        let Some(pending) = self.0.app.get().and_then(|app| app.pending(&key(host))) else {
            return;
        };
        let cancelled = SignInFailure::new("cancelled", "The sign-in was cancelled.");
        pending.give_up(cancelled).await;
    }
}
