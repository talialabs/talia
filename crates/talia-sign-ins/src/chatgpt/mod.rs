//! A ChatGPT account whose login the server keeps, for `codex` to use: upstream's
//! `CodexChatGptAuth.ts`.
//!
//! OpenAI's own sign-in asks the person whether this app may use their
//! subscription, and gives the app a registration of its own and tokens. They
//! are in the secrets folder ([`secrets`]), readable by the user only, and go
//! nowhere but to OpenAI and to the `codex` that runs with them. None of the
//! types that hold one has a `Debug`.

pub mod broker;
mod callback;
mod oauth;
mod page;
pub mod secrets;
pub mod token;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use talia_kernel::Env;
use talia_prims::Random;
use talia_prims::clock::timeout;
use talia_prims::random::next_int_between;
use tokio::sync::OwnedMutexGuard;
use tokio_util::task::TaskTracker;
use url::Url;

use crate::OnChanged;
use crate::flow::{Attempt, CallbackMode, Interaction, Method, Refused, SignIn, refused};
use crate::hex;
use callback::{Listener, Returned};
use oauth::{Failure, OAuth, form};
use secrets::{Secrets, name_of};

pub use callback::answer_to;
pub use oauth::Place;
pub use page::return_url;

/// What a person has to allow.
const SHARING: &str = "chatgpt.tokens.use.direct";
const SCOPES: &str =
    "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
/// The client of an app that OpenAI does not know yet: it registers one.
const NEW_CLIENT: &str = "dynamic_agent_client";
const PROFILE: &str = "chatgpt-profile:";
const OTHER_ACCOUNT: &str = "chatgpt-change-account";
/// Tokens are renewed this long before they end.
const RENEWAL_MARGIN_MS: f64 = 3.0 * 60_000.0;
const RENEWAL_TIMEOUT: Duration = Duration::from_secs(20);
const REVOCATION_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a server that stops waits for tokens that are still to be saved.
const CLOSING_TIMEOUT: Duration = Duration::from_secs(20);
const MOST_SHOWN: usize = 30;

/// An email that is `null` is known not to be there.
fn known<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Option<Option<String>>, D::Error> {
    Option::deserialize(from).map(Some)
}

/// `Registration`, also upstream's `ChatGptReconnectProfile`: an account that
/// this app was allowed to use once. It gives no access.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Registration {
    pub client_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sharing_enabled: Option<bool>,
    #[serde(
        default,
        deserialize_with = "known",
        skip_serializing_if = "Option::is_none"
    )]
    pub email: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirect_uri: Option<String>,
    /// Only on its way to another server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id_token_hint: Option<String>,
}

impl Registration {
    fn of(client: &str, redirect: &str) -> Self {
        Self {
            client_id: client.to_owned(),
            subject: None,
            connection_label: None,
            sharing_enabled: None,
            email: None,
            redirect_uri: Some(redirect.to_owned()),
            id_token_hint: None,
        }
    }

    fn email(&self) -> Option<&str> {
        let email = self.email.as_ref()?.as_deref();
        email.filter(|email| !email.is_empty())
    }
}

/// `CodexChatGptCredentials`.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Credentials {
    pub client_id: String,
    pub access_token: String,
    pub refresh_token: Option<String>,
    /// In milliseconds, as the next one.
    pub expires_at: f64,
    pub earliest_refresh_at: Option<f64>,
    pub scopes: Vec<String>,
    pub subject: String,
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuer: Option<String>,
}

impl Credentials {
    /// Whether the person allowed `codex` to use the subscription.
    pub fn shares(&self) -> bool {
        self.scopes.iter().any(|scope| scope == SHARING)
    }

    /// `profileKey`: names a sign-in without giving it away. Another sign-in,
    /// also of the same account, has another one.
    pub fn key(&self) -> String {
        let sign_in = json!([self.client_id, self.subject, self.id_token]);
        hex(&Sha256::digest(talia_json::stringify(&sign_in)))
    }
}

/// `ChatGptTransferredProfile`: a login on its way from another server.
#[derive(Clone, Serialize, Deserialize)]
pub struct Transferred {
    pub registration: Registration,
    pub credentials: Credentials,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sessions {
    active_client_id: Option<String>,
    sessions: Vec<Credentials>,
}

impl Sessions {
    fn of(&self, client: Option<&str>) -> Option<&Credentials> {
        let mut sessions = self.sessions.iter();
        sessions.find(|session| Some(session.client_id.as_str()) == client)
    }

    fn active(&self) -> Option<&Credentials> {
        self.of(self.active_client_id.as_deref())
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Registrations {
    profiles: Vec<Registration>,
    last_client_id: Option<String>,
}

impl Registrations {
    fn of(&self, client: Option<&str>) -> Option<&Registration> {
        let mut profiles = self.profiles.iter();
        profiles.find(|profile| Some(profile.client_id.as_str()) == client)
    }
}

/// Both files held one of theirs alone in older versions.
#[derive(Deserialize)]
#[serde(untagged)]
enum Saved<All, One> {
    All(All),
    One(One),
}

fn is_client_id(id: &str) -> bool {
    let rest = id.strip_prefix("oaiapp_").unwrap_or_default();
    let is_word = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
    !rest.is_empty() && rest.chars().all(is_word)
}

/// `http://127.0.0.1:<port>/auth/callback` or the same with `localhost`.
fn is_redirect(uri: &str) -> bool {
    let rest = uri.strip_prefix("http://127.0.0.1:");
    let rest = rest.or_else(|| uri.strip_prefix("http://localhost:"));
    let port = rest.and_then(|rest| rest.strip_suffix(callback::PATH));
    port.is_some_and(|port| {
        (1..=5).contains(&port.len())
            && !port.starts_with('0')
            && port.bytes().all(|digit| digit.is_ascii_digit())
    })
}

impl Registration {
    fn is_valid(&self) -> bool {
        is_client_id(&self.client_id) && self.redirect_uri.as_deref().is_none_or(is_redirect)
    }
}

/// The login of one instance. All that reads and changes it in turn holds
/// `turn`, so there is one of these for each instance and server.
pub struct Account {
    secrets: Arc<dyn Secrets>,
    sessions_name: String,
    registrations_name: String,
    turn: Arc<tokio::sync::Mutex<()>>,
    /// What has to come to its end whoever waits for it: tokens that OpenAI
    /// gave out once and that are not saved yet.
    unfinished: TaskTracker,
    oauth: OAuth,
    env: Env,
    random: Arc<dyn Random>,
    /// Which server this is, for OpenAI (`ext_agent_host_id`).
    host_id: String,
    /// Where the browser goes from the last page, if the client does not say.
    pub default_return_url: Option<String>,
}

/// What an [`Account`] is made of.
#[derive(Clone)]
pub struct Parts {
    pub secrets: Arc<dyn Secrets>,
    pub place: Place,
    pub env: Env,
    pub random: Arc<dyn Random>,
    pub environment_id: String,
    pub default_return_url: Option<String>,
}

impl Account {
    pub fn new(instance: &str, parts: Parts) -> Arc<Self> {
        // A stand-in's logins have names of their own: a real one is never
        // read, sent or written over while it takes OpenAI's place.
        let apart = if parts.place.stand_in {
            "-stand-in"
        } else {
            ""
        };
        let name = |of: &str| name_of(&format!("{of}{apart}"), instance);
        Arc::new(Self {
            sessions_name: name("codex-chatgpt"),
            registrations_name: name("codex-chatgpt-registration"),
            turn: Arc::default(),
            unfinished: TaskTracker::new(),
            oauth: OAuth::new(parts.place, Arc::clone(&parts.env.clock)),
            secrets: parts.secrets,
            env: parts.env,
            random: parts.random,
            host_id: format!("urn:uuid:{}", parts.environment_id),
            default_return_url: parts.default_return_url,
        })
    }

    /// Names the login among those of other instances.
    pub fn binding(&self) -> &str {
        &self.sessions_name
    }

    async fn turn(&self) -> OwnedMutexGuard<()> {
        Arc::clone(&self.turn).lock_owned().await
    }

    /// Waits for the tokens that are still to be saved, but not for ever.
    pub async fn close(&self) {
        self.unfinished.close();
        let _ = timeout(&*self.env.clock, CLOSING_TIMEOUT, self.unfinished.wait()).await;
    }

    async fn blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce(&dyn Secrets) -> std::io::Result<T> + Send + 'static,
    ) -> Result<T, ()> {
        let secrets = Arc::clone(&self.secrets);
        let done = tokio::task::spawn_blocking(move || work(&*secrets)).await;
        done.map_err(|_| ())?.map_err(|_| ())
    }

    async fn load(&self, name: &str) -> Result<Option<Vec<u8>>, ()> {
        let name = name.to_owned();
        self.blocking(move |secrets| secrets.get(&name)).await
    }

    async fn store(&self, name: &str, content: &impl Serialize) -> Result<(), ()> {
        let content = talia_json::to_string(content).map_err(|_| ())?;
        let name = name.to_owned();
        self.blocking(move |secrets| secrets.set(&name, content.as_bytes()))
            .await
    }

    async fn sessions(&self) -> Result<Sessions, Refused> {
        let saved = self.load(&self.sessions_name).await;
        let saved =
            saved.map_err(|()| refused("read", "Could not read the saved ChatGPT connection."))?;
        let Some(saved) = saved else {
            return Ok(Sessions::default());
        };
        match serde_json::from_slice(&saved) {
            Ok(Saved::All(all)) => Ok(all),
            Ok(Saved::<Sessions, Credentials>::One(one)) => Ok(Sessions {
                active_client_id: Some(one.client_id.clone()),
                sessions: vec![one],
            }),
            Err(_) => Err(refused(
                "read",
                "The saved ChatGPT connection is invalid. Sign in again.",
            )),
        }
    }

    /// Who is signed in.
    pub async fn read(&self) -> Result<Option<Credentials>, Refused> {
        Ok(self.sessions().await?.active().cloned())
    }

    async fn write_sessions(&self, sessions: &Sessions) -> Result<(), Refused> {
        let stored = self.store(&self.sessions_name, sessions).await;
        stored.map_err(|()| refused("save", "Could not save the ChatGPT connection."))
    }

    /// With the last one used first, each with a label.
    async fn registrations(&self) -> Result<Registrations, Refused> {
        let failed = |detail| refused("registration", detail);
        let saved = self
            .load(&self.registrations_name)
            .await
            .map_err(|()| failed("Could not read the ChatGPT sign-in registration. Try again."))?;
        let Some(saved) = saved else {
            return Ok(Registrations::default());
        };
        let saved = match serde_json::from_slice(&saved) {
            Ok(Saved::All(all)) => Some(all),
            Ok(Saved::<Registrations, Registration>::One(one)) => Some(Registrations {
                last_client_id: Some(one.client_id.clone()),
                profiles: vec![one],
            }),
            Err(_) => None,
        };
        let is_valid = |saved: &Registrations| saved.profiles.iter().all(Registration::is_valid);
        let mut saved = saved
            .filter(is_valid)
            .ok_or_else(|| failed("The saved ChatGPT sign-in registration is invalid."))?;
        for (index, profile) in saved.profiles.iter_mut().enumerate() {
            let label = || format!("Connection {}", index + 1);
            profile.connection_label.get_or_insert_with(label);
        }
        let last = saved.last_client_id.clone();
        // Keeps the others in their order.
        saved
            .profiles
            .sort_by_key(|profile| Some(&profile.client_id) != last.as_ref());
        Ok(saved)
    }

    async fn save_registration(&self, mut profile: Registration) -> Result<(), Refused> {
        let mut saved = self.registrations().await?;
        let is_taken = |label: &String| {
            let mut profiles = saved.profiles.iter();
            profiles.any(|entry| entry.connection_label.as_ref() == Some(label))
        };
        let free = (saved.profiles.len() + 1..).map(|number| format!("Connection {number}"));
        let free = free.into_iter().find(|label| !is_taken(label));
        let known = saved.of(Some(&profile.client_id));
        let known = known.and_then(|entry| entry.connection_label.clone());
        profile.connection_label = known.or(profile.connection_label).or(free);
        profile.id_token_hint = None;
        saved.last_client_id = Some(profile.client_id.clone());
        saved
            .profiles
            .retain(|entry| entry.client_id != profile.client_id);
        saved.profiles.insert(0, profile);
        let stored = self.store(&self.registrations_name, &saved).await;
        stored.map_err(|()| {
            refused(
                "registration",
                "Could not save the ChatGPT sign-in registration. Try again.",
            )
        })
    }

    async fn save(&self, credentials: Credentials, activate: bool) -> Result<(), Refused> {
        let mut saved = self.sessions().await?;
        if activate {
            saved.active_client_id = Some(credentials.client_id.clone());
        }
        saved
            .sessions
            .retain(|session| session.client_id != credentials.client_id);
        saved.sessions.push(credentials);
        self.write_sessions(&saved).await
    }

    /// Forgets the tokens of who is signed in. The registration stays, so that
    /// the same person can come back.
    async fn remove(&self) -> Result<(), Refused> {
        let mut saved = self.sessions().await?;
        if let Some(active) = saved.active() {
            let registrations = self.registrations().await?;
            let profile = registrations.of(Some(&active.client_id));
            let is_partly_known = |it: &&Registration| it.subject.is_none() || it.email.is_none();
            if let Some(profile) = profile.filter(is_partly_known) {
                let profile = Registration {
                    subject: Some(active.subject.clone()),
                    email: Some(active.email.clone()),
                    ..profile.clone()
                };
                self.save_registration(profile).await?;
            }
        }
        let active = saved.active_client_id.take();
        saved
            .sessions
            .retain(|session| Some(&session.client_id) != active.as_ref());
        if !saved.sessions.is_empty() {
            return self.write_sessions(&saved).await;
        }
        let name = self.sessions_name.clone();
        let removed = self.blocking(move |secrets| secrets.remove(&name)).await;
        removed.map_err(|()| {
            refused(
                "disconnect",
                "Could not clear the ChatGPT connection. Try again.",
            )
        })
    }

    #[allow(clippy::cast_precision_loss)]
    fn now(&self) -> f64 {
        self.env.clock.now_millis() as f64
    }

    fn random_token(&self, bytes: usize) -> String {
        let mut token = vec![0; bytes];
        self.random.fill(&mut token);
        URL_SAFE_NO_PAD.encode(token)
    }

    /// The tokens of who is signed in, renewed if they are about to end. `key`:
    /// only if it is still this sign-in ([`Credentials::key`]).
    ///
    /// A refresh token works once, so what replaces it is saved even when nobody
    /// waits for the answer any more.
    pub async fn access(self: &Arc<Self>, key: Option<String>) -> Result<Credentials, Refused> {
        let this = Arc::clone(self);
        let renewed = self.unfinished.spawn(async move {
            let _turn = this.turn().await;
            // The process may end before what replaces the token is saved.
            if this.unfinished.is_closed() {
                return Err(refused("refresh", "The server is stopping."));
            }
            this.renewed(key).await
        });
        let failed = |_| refused("refresh", COULD_NOT_RENEW);
        renewed.await.map_err(failed)?
    }

    /// The models of who is signed in, if that is still the sign-in `key`.
    pub async fn catalog(self: &Arc<Self>, key: &str) -> Option<Value> {
        let credentials = self.access(Some(key.to_owned())).await.ok()?;
        self.oauth.catalog(&credentials.access_token).await
    }

    async fn renewed(&self, key: Option<String>) -> Result<Credentials, Refused> {
        let failed = |detail| refused("refresh", detail);
        let saved = self.read().await?;
        let mut credentials =
            saved.ok_or_else(|| refused("access", "Sign in with ChatGPT to use managed Codex."))?;
        if key.is_some_and(|key| key != credentials.key()) {
            let detail = "The ChatGPT connection changed. Start a new session.";
            return Err(refused("access", detail));
        }
        if !credentials.shares() {
            return Err(refused(
                "sharing",
                "Token sharing is disabled. Sign in with ChatGPT and enable token sharing.",
            ));
        }
        let now = self.now();
        let holds = credentials.expires_at > now;
        if credentials.expires_at - now > RENEWAL_MARGIN_MS {
            return Ok(credentials);
        }
        if credentials.earliest_refresh_at.is_some_and(|at| at > now) {
            return if holds {
                Ok(credentials)
            } else {
                Err(failed(
                    "ChatGPT cannot renew this connection yet. Try again shortly.",
                ))
            };
        }
        let Some(token) = credentials
            .refresh_token
            .clone()
            .filter(|it| !it.is_empty())
        else {
            if holds {
                return Ok(credentials);
            }
            self.remove().await?;
            return Err(failed("Your ChatGPT connection expired. Sign in again."));
        };
        let fields = [
            ("grant_type", "refresh_token"),
            ("client_id", &credentials.client_id),
            ("refresh_token", &token),
            ("resource", &self.oauth.place.resource),
        ];
        let tokens = self.oauth.exchange(&fields);
        let tokens = timeout(&*self.env.clock, RENEWAL_TIMEOUT, tokens).await;
        let tokens = match tokens.unwrap_or(Err(Failure::Transient(COULD_NOT_RENEW))) {
            Ok(tokens) => tokens,
            Err(Failure::Refused(error)) if error.operation == "refresh" => {
                self.remove().await?;
                return Err(failed(COULD_NOT_RENEW));
            }
            Err(Failure::Refused(error)) if error.operation == "client" => return Err(error),
            // Whoever uses it asks again soon.
            Err(Failure::Transient(_)) if credentials.expires_at > self.now() => {
                return Ok(credentials);
            }
            Err(_) => return Err(failed(COULD_NOT_RENEW)),
        };
        let earliest = tokens.earliest_refresh_at();
        let scopes = tokens.scopes();
        let (Some(refresh_token), true) = (&tokens.refresh_token, tokens.is_bearer()) else {
            return Err(failed(
                "ChatGPT returned an invalid renewal. Sign in again.",
            ));
        };
        credentials.access_token.clone_from(&tokens.access_token);
        credentials.refresh_token = Some(refresh_token.clone());
        credentials.expires_at = now + tokens.expires_in * 1000.0;
        credentials.earliest_refresh_at = earliest;
        credentials.scopes = scopes;
        self.save(credentials.clone(), true).await?;
        if !credentials.shares() {
            return Err(refused(
                "sharing",
                "ChatGPT token sharing is no longer enabled. Sign in again.",
            ));
        }
        if credentials.expires_at <= self.now() {
            return Err(failed(COULD_NOT_RENEW));
        }
        Ok(credentials)
    }

    /// Saves what a sign-in has led to. It has the account's turn until all of it
    /// is saved, also when the sign-in is given up meanwhile: whoever signs out
    /// then finds the login and removes it.
    async fn keep(
        self: &Arc<Self>,
        turn: OwnedMutexGuard<()>,
        login: Login,
    ) -> Result<(), Refused> {
        let this = Arc::clone(self);
        let kept = self.unfinished.spawn(async move {
            let _turn = turn;
            this.save_login(login).await
        });
        let failed = |_| refused("save", "Could not save the ChatGPT connection.");
        kept.await.map_err(failed)?
    }

    async fn save_login(&self, login: Login) -> Result<(), Refused> {
        let Login {
            registration,
            credentials,
        } = login;
        let client = registration.client_id.clone();
        self.save_registration(registration).await?;
        let Some(credentials) = credentials else {
            return Err(refused("exchange", CODE_EXPIRED));
        };
        let shares = credentials.shares();
        let previous = self.read().await?;
        // An account that may not be used does not take the place of one that may.
        self.save(credentials, shares || previous.is_none()).await?;
        if shares {
            return Ok(());
        }
        let is_new = previous.is_some_and(|previous| previous.client_id != client);
        Err(refused(
            "sharing",
            if is_new {
                "Token sharing was not enabled for the new account. Your existing ChatGPT connection is unchanged."
            } else {
                "Signed in with ChatGPT, but token sharing is disabled. Sign in again and enable token sharing, or use another provider."
            },
        ))
    }

    /// `reconnectProfile`: what another server needs to sign the same account in
    /// for this one. `None`: it starts anew.
    pub async fn reconnect_profile(&self, method: &str) -> Result<Option<Registration>, Refused> {
        if method == OTHER_ACCOUNT {
            return Ok(None);
        }
        let registrations = self.registrations().await?;
        let sessions = self.sessions().await?;
        let named = method.strip_prefix(PROFILE);
        let active = sessions.active().map(|active| active.client_id.as_str());
        let client = named.or(active).or(registrations.last_client_id.as_deref());
        let Some(profile) = registrations.of(client) else {
            return if named.is_some() {
                let detail = "This saved connection is no longer available.";
                Err(refused("export", detail))
            } else {
                Ok(None)
            };
        };
        let session = sessions.of(client);
        Ok(Some(Registration {
            id_token_hint: session.and_then(|session| session.id_token.clone()),
            ..profile.clone()
        }))
    }

    /// `exportProfile`: the login of who has just signed in, for the server that
    /// asked for it.
    pub async fn export(&self) -> Result<Transferred, Refused> {
        let failed = || {
            refused(
                "export",
                "Complete ChatGPT sign-in before transferring this connection.",
            )
        };
        let credentials = self.read().await?.ok_or_else(failed)?;
        let registrations = self.registrations().await?;
        let registration = registrations.of(Some(&credentials.client_id));
        let registration = registration.cloned().ok_or_else(failed)?;
        if credentials.id_token.is_none() || credentials.issuer.is_none() {
            return Err(failed());
        }
        Ok(Transferred {
            registration,
            credentials,
        })
    }

    /// Takes over a login that another server got for this one, if OpenAI
    /// signed it and all of it is of one account. `stop` ends the sessions first.
    pub async fn import(
        &self,
        transferred: Transferred,
        flow: &crate::flow::Flow,
        stop: crate::flow::StopSessions,
    ) -> Result<Value, Refused> {
        let _turn = self.turn().await;
        let failed = |detail| refused("import", detail);
        let Transferred {
            registration,
            credentials,
        } = &transferred;
        let endpoints = self.oauth.endpoints().await?;
        let token = credentials.id_token.as_deref().unwrap_or_default();
        if !registration.is_valid()
            || credentials.client_id != registration.client_id
            || credentials.issuer.as_ref() != Some(&endpoints.issuer)
            || !credentials.shares()
            || credentials.expires_at <= self.now()
        {
            return Err(failed(
                "The transferred ChatGPT connection is invalid or expired.",
            ));
        }
        let identity = self.oauth.identity(token, &credentials.client_id).await;
        let identity = identity
            .map_err(|_| failed("The transferred ChatGPT identity could not be verified."))?;
        if identity.subject != credentials.subject
            || registration.subject.as_ref() != Some(&credentials.subject)
            || identity.email != credentials.email
            || registration
                .email
                .as_ref()
                .is_some_and(|email| *email != credentials.email)
        {
            return Err(failed(
                "The transferred ChatGPT identity does not match its profile.",
            ));
        }
        let save = async {
            let saved = self.registrations().await?;
            let existing = saved.of(Some(&registration.client_id));
            let subject = existing.and_then(|existing| existing.subject.as_ref());
            if subject.is_some_and(|subject| *subject != credentials.subject) {
                return Err(failed(
                    "The transferred identity conflicts with the saved ChatGPT connection.",
                ));
            }
            self.save_registration(registration.clone()).await?;
            self.save(credentials.clone(), true).await
        };
        flow.adopt(save, stop).await
    }

    /// Remembers an account of the server that asks for this sign-in.
    pub async fn remember(&self, registration: Registration) -> Result<(), Refused> {
        if !registration.is_valid() {
            return Err(refused("start", "This ChatGPT profile is invalid."));
        }
        self.save_registration(registration).await
    }
}

const CODE_EXPIRED: &str =
    "This sign-in code expired. Reconnect the saved ChatGPT profile to start a fresh sign-in.";
const COULD_NOT_RENEW: &str = "Could not renew the ChatGPT connection. Retry, or sign in again.";

/// Signs in and out of an [`Account`].
pub struct ChatGptSignIn {
    pub account: Arc<Account>,
    /// Of the server this one signs in for ([`Registration::id_token_hint`]).
    pub hint: Option<String>,
    pub on_changed: OnChanged,
}

/// What one attempt goes with.
struct Going {
    /// The account that is signed in again.
    registration: Option<Registration>,
    previous: Option<Credentials>,
    state: String,
    nonce: String,
    verifier: String,
    redirect: String,
}

/// What came back from the browser or the person.
struct Came {
    going: Going,
    url: Url,
    /// The browser, if it is what came. It waits for a page.
    returned: Option<Returned>,
    /// Its connection ends with this.
    _listener: Option<Listener>,
}

/// What a sign-in has led to and is not saved yet.
struct Login {
    registration: Registration,
    /// `None`: the code was too old. The account can be used for another try.
    credentials: Option<Credentials>,
}

fn given_up() -> Refused {
    refused("start", "Sign-in was given up.")
}

impl ChatGptSignIn {
    /// What came back is of this attempt. Has the tokens fetched.
    async fn redeem(&self, attempt: &Attempt, going: &Going, url: &Url) -> Result<Login, Refused> {
        let account = &*self.account;
        let oauth = &account.oauth;
        let text = |name: &str| {
            let mut pairs = url.query_pairs();
            pairs.find_map(|(key, value)| (key == name).then(|| value.into_owned()))
        };
        if let Some(error) = text("error") {
            return Err(refused(
                "callback",
                if error == "access_denied" {
                    "ChatGPT sign-in was declined. Sign in again when you are ready."
                } else {
                    "ChatGPT sign-in could not be completed. Start again."
                },
            ));
        }
        let registered = going.registration.as_ref();
        let registered = registered.map(|known| known.client_id.clone());
        let named = text("client_id");
        let client = registered.clone().or_else(|| named.clone());
        let is_other = registered.is_some() && named.is_some() && named != registered;
        let client = client.filter(|client| is_client_id(client) && !is_other);
        let (Some(client), Some(code)) = (client, text("code").filter(|it| !it.is_empty())) else {
            return Err(refused(
                "callback",
                "ChatGPT registration is incomplete. Start sign-in again.",
            ));
        };
        attempt.verifying();
        let issued_at = account.now();
        let fields = [
            ("grant_type", "authorization_code"),
            ("client_id", &client),
            ("code", &code),
            ("code_verifier", &going.verifier),
            ("redirect_uri", &going.redirect),
            ("resource", &oauth.place.resource),
        ];
        let tokens = match oauth.exchange(&fields).await {
            Ok(tokens) => tokens,
            Err(Failure::Transient(detail)) => return Err(refused("exchange", detail)),
            Err(Failure::Refused(error)) if error.operation == "code-expired" => {
                if registered.is_some() {
                    return Err(refused("exchange", CODE_EXPIRED));
                }
                return Ok(Login {
                    registration: Registration::of(&client, &going.redirect),
                    credentials: None,
                });
            }
            Err(Failure::Refused(error)) => return Err(error),
        };
        let failed = |detail| refused("verify", detail);
        let Some(id_token) = tokens.id_token.clone().filter(|it| !it.is_empty()) else {
            return Err(failed(
                "ChatGPT did not return a verified identity. Sign in again.",
            ));
        };
        let identity = oauth.identity(&id_token, &client).await.ok();
        let identity = identity
            .filter(|identity| identity.nonce == Some(json!(going.nonce)))
            .ok_or_else(|| failed("ChatGPT sign-in could not be verified. Start again."))?;

        let previous = going.previous.as_ref();
        if let Some(registered) = &registered {
            let saved = going
                .registration
                .as_ref()
                .and_then(|it| it.subject.as_ref());
            let of_session = previous.filter(|previous| previous.client_id == *registered);
            let expected = saved.or(of_session.map(|previous| &previous.subject));
            if expected.is_some_and(|expected| *expected != identity.subject) {
                return Err(failed(
                    "This sign-in returned a different ChatGPT account. Use the different-account sign-in option instead. Your saved connection is unchanged.",
                ));
            }
        }
        let saved = account.registrations().await?;
        let conflicts = saved.of(Some(&client)).is_some_and(|known| {
            let is_local = |uri: &str| uri.starts_with("http://127.0.0.1:");
            known
                .redirect_uri
                .as_deref()
                .is_some_and(|uri| !is_local(uri))
                || known
                    .subject
                    .as_ref()
                    .is_some_and(|subject| *subject != identity.subject)
        });
        if conflicts {
            return Err(failed(
                "ChatGPT returned a conflicting account registration. Start again.",
            ));
        }
        if !tokens.is_bearer() {
            return Err(failed(
                "ChatGPT returned an unsupported connection. Sign in again.",
            ));
        }
        let credentials = Credentials {
            client_id: client.clone(),
            expires_at: issued_at + tokens.expires_in * 1000.0,
            earliest_refresh_at: tokens.earliest_refresh_at(),
            scopes: tokens.scopes(),
            access_token: tokens.access_token,
            refresh_token: tokens.refresh_token,
            subject: identity.subject.clone(),
            email: identity.email.clone(),
            id_token: Some(id_token),
            issuer: Some(oauth.endpoints().await?.issuer.clone()),
        };
        let registration = Registration {
            subject: Some(identity.subject),
            email: Some(identity.email),
            sharing_enabled: Some(credentials.shares()),
            ..Registration::of(&client, &going.redirect)
        };
        Ok(Login {
            registration,
            credentials: Some(credentials),
        })
    }

    /// OpenAI's page to sign in and allow the use.
    async fn link(
        &self,
        going: &Going,
        hint: Option<&str>,
        asks_again: bool,
    ) -> Result<String, Refused> {
        let account = &*self.account;
        let endpoints = account.oauth.endpoints().await?;
        let failed = |_| {
            refused(
                "verify",
                "ChatGPT sign-in configuration could not be verified.",
            )
        };
        let mut url = Url::parse(&endpoints.authorization_endpoint).map_err(failed)?;
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(&going.verifier));
        let mut fields = Vec::new();
        if let Some(known) = &going.registration {
            fields.push(("client_id", known.client_id.as_str()));
            fields.extend(known.email().map(|email| ("login_hint", email)));
            fields.extend(hint.map(|hint| ("id_token_hint", hint)));
            if asks_again {
                fields.push(("prompt", "consent"));
            }
        } else {
            // The person sees this name when they allow it, and later in the
            // list of apps in their ChatGPT settings.
            fields.extend([("client_id", NEW_CLIENT), ("agent_name_hint", "talia")]);
        }
        fields.extend([
            ("ext_agent_host_id", account.host_id.as_str()),
            ("response_type", "code"),
            ("redirect_uri", &going.redirect),
            ("scope", SCOPES),
            ("resource", &account.oauth.place.resource),
            ("state", &going.state),
            ("nonce", &going.nonce),
            ("code_challenge_method", "S256"),
            ("code_challenge", &challenge),
        ]);
        url.set_query(Some(&form(&fields)));
        Ok(url.into())
    }

    /// Sends the person to OpenAI's page and waits until they are back.
    async fn ask(&self, method: &str, attempt: &Attempt) -> Result<Came, Refused> {
        let account = &*self.account;
        account.oauth.endpoints().await?;
        let sessions = account.sessions().await?;
        let previous = sessions.active().cloned();
        let registrations = account.registrations().await?;
        let last = registrations.last_client_id.as_deref();
        let active = previous
            .as_ref()
            .map(|previous| previous.client_id.as_str());
        let selected = method.strip_prefix(PROFILE).or(active).or(last);
        let saved = registrations.of(selected);
        let saved = saved.filter(|_| method != OTHER_ACCOUNT);
        // One of an older version cannot be used from here. The account gets a
        // new one.
        let is_usable = |it: &&Registration| {
            let uri = it.redirect_uri.as_deref();
            !uri.is_some_and(|uri| uri.contains("//localhost:"))
        };
        let registration = saved.filter(is_usable).cloned();
        let session = sessions.of(selected);

        let state = account.random_token(32);
        let used = Arc::new(AtomicBool::new(false));
        let mut listener = if attempt.callback.mode == Some(CallbackMode::Client) {
            None
        } else {
            let open = {
                let clock = Arc::clone(&account.env.clock);
                Listener::open(state.clone(), Arc::clone(&used), clock).await
            };
            let failed = |_| {
                refused(
                    "callback",
                    "Could not start the local sign-in callback. Try again.",
                )
            };
            Some(open.map_err(failed)?)
        };
        // In the client's browser nothing answers there; the person pastes the
        // address.
        let port = listener.as_ref().map_or_else(
            || next_int_between(&*account.random, 49_152, 65_535),
            |listener| i64::from(listener.port),
        );
        let going = Going {
            registration,
            previous,
            state,
            nonce: account.random_token(32),
            verifier: account.random_token(64),
            redirect: format!("http://127.0.0.1:{port}{}", callback::PATH),
        };
        let hint = session.and_then(|session| session.id_token.as_deref());
        let hint = hint.or(self.hint.as_deref());
        let asks_again = saved.is_some_and(|saved| saved.sharing_enabled == Some(false))
            || session.is_some_and(|session| !session.shares());
        let mut replies = attempt.ask(Interaction::Browser {
            id: attempt.id.clone(),
            url: self.link(&going, hint, asks_again).await?,
            requires_consent: false,
            accepts_callback: Some(true),
            callback_kind: None,
        });
        let by_browser = async {
            match &mut listener {
                Some(listener) => listener.returned().await,
                None => std::future::pending().await,
            }
        };
        let by_hand = async {
            loop {
                let reply = replies.next().await;
                let url = callback::answer_to(reply.pasted(), &going.redirect, &going.state);
                let url = url.filter(|_| !used.swap(true, Ordering::SeqCst));
                if let Some(url) = url {
                    reply.answer(Ok(()));
                    return url;
                }
                reply.answer(Err(refused(
                    "complete",
                    "This redirect URL does not belong to the active ChatGPT sign-in.",
                )));
            }
        };
        let (url, returned): (Url, Option<Returned>) = tokio::select! {
            returned = by_browser => (returned.url.clone(), Some(returned)),
            url = by_hand => (url, None),
        };
        Ok(Came {
            going,
            url,
            returned,
            _listener: listener,
        })
    }

    async fn go(&self, method: &str, attempt: &Attempt) -> Result<(), Refused> {
        let account = &self.account;
        let turn = tokio::select! {
            turn = account.turn() => turn,
            () = attempt.stopped() => return Err(given_up()),
        };
        let mut came = tokio::select! {
            came = self.ask(method, attempt) => came?,
            () = attempt.stopped() => return Err(given_up()),
        };
        let login = tokio::select! {
            // One that is given up saves nothing any more.
            biased;
            () = attempt.stopped() => Err(given_up()),
            login = self.redeem(attempt, &came.going, &came.url) => login,
        };
        // From here on it is not given up: the login is saved as a whole.
        let result = match login {
            Ok(login) => account.keep(turn, login).await,
            Err(error) => Err(error),
        };
        if let Some(returned) = came.returned.take() {
            let back = attempt
                .callback
                .return_url
                .as_deref()
                .and_then(page::return_url);
            let back = back.or_else(|| {
                let default = account.default_return_url.as_deref();
                default.and_then(page::return_url)
            });
            let page = page::page(result.is_ok(), back.as_deref(), account.random_token(24));
            returned.show(&*account.env.clock, page).await;
        }
        result
    }
}

#[async_trait]
impl SignIn for ChatGptSignIn {
    async fn methods(&self) -> Result<Vec<Method>, Refused> {
        let registrations = self.account.registrations().await?;
        let sessions = self.account.sessions().await?;
        let active = sessions.active().map(|active| active.client_id.as_str());
        let current = active.or(registrations.last_client_id.as_deref());
        let mut profiles: Vec<&Registration> = registrations.profiles.iter().collect();
        profiles.sort_by_key(|profile| Some(profile.client_id.as_str()) != current);
        let email = registrations.of(current).and_then(Registration::email);
        let mut methods = vec![
            Method {
                id: "chatgpt".to_owned(),
                account_email: email.map(str::to_owned),
                can_remove: None,
                name: "Sign in with ChatGPT".to_owned(),
                description: email.map(|email| format!("Reconnect {email}.")),
                kind: "agent",
            },
            Method {
                id: OTHER_ACCOUNT.to_owned(),
                account_email: None,
                can_remove: None,
                name: "Use a different ChatGPT account".to_owned(),
                description: Some("Register a connection for another ChatGPT account.".to_owned()),
                kind: "agent",
            },
        ];
        let label = |profile: &Registration| profile.connection_label.clone().unwrap_or_default();
        methods.extend(profiles.into_iter().take(MOST_SHOWN).map(|profile| {
            let is_used = sessions.of(Some(&profile.client_id)).is_some();
            let email = match &profile.email {
                Some(Some(email)) => email.as_str(),
                _ => "ChatGPT account",
            };
            Method {
                id: format!("{PROFILE}{}", profile.client_id),
                account_email: profile.email().map(str::to_owned),
                can_remove: Some(profile.subject.is_none() && !is_used),
                name: format!("{email} · {}", label(profile)),
                description: Some("Reuse this account's original sign-in registration.".to_owned()),
                kind: "agent",
            }
        }));
        Ok(methods)
    }

    fn saves_accounts(&self) -> bool {
        true
    }

    async fn authenticate(&self, method: &str, attempt: &Attempt) -> Result<(), Refused> {
        self.go(method, attempt).await
    }

    /// The check of the instance asks for the login, which nobody gets while it
    /// may be changing.
    fn settled(&self) {
        tokio::spawn((self.on_changed)());
    }

    /// A registration that never led to an account.
    async fn remove_method(&self, method: &str) -> Result<(), Refused> {
        let failed = |detail| refused("removeMethod", detail);
        let account = &*self.account;
        let _turn = account.turn().await;
        let mut saved = account.registrations().await?;
        let sessions = account.sessions().await?;
        let client = method.strip_prefix(PROFILE);
        let profile = saved.of(client).filter(|profile| {
            profile.subject.is_none() && sessions.of(Some(&profile.client_id)).is_none()
        });
        let Some(client) = profile.map(|profile| profile.client_id.clone()) else {
            return Err(failed(
                "Only incomplete ChatGPT connections can be removed.",
            ));
        };
        saved.profiles.retain(|profile| profile.client_id != client);
        if saved.last_client_id.as_ref() == Some(&client) {
            let first = saved.profiles.first();
            saved.last_client_id = first.map(|first| first.client_id.clone());
        }
        let stored = account.store(&account.registrations_name, &saved).await;
        stored.map_err(|()| failed("Could not remove the saved ChatGPT connection. Try again."))
    }

    async fn logout(&self) -> Result<Option<String>, Refused> {
        let account = &*self.account;
        let _turn = account.turn().await;
        let active = account.read().await?;
        let clock = &*account.env.clock;
        let token = active.as_ref().and_then(|active| {
            let token = active.refresh_token.as_deref();
            token.map(|token| (token, active.client_id.as_str()))
        });
        let mut confirmed = token.is_none();
        if let Some((token, client)) = token {
            for wait in [
                Some(Duration::from_millis(250)),
                Some(Duration::from_secs(1)),
                None,
            ] {
                let revoked = account.oauth.revoke(token, client);
                let revoked = timeout(clock, REVOCATION_TIMEOUT, revoked).await;
                let (is_done, again) = revoked.unwrap_or((false, true));
                confirmed = is_done;
                let Some(wait) = wait.filter(|_| again && !is_done) else {
                    break;
                };
                clock.sleep(wait).await;
            }
        }
        account.remove().await?;
        Ok((!confirmed).then(|| {
            "Signed out locally. Remote revocation could not be confirmed. Disconnect the app in ChatGPT Settings.".to_owned()
        }))
    }
}
