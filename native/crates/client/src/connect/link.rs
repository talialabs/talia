//! Linking a machine to the person's account, and ending the link. Upstream:
//! `apps/web/src/cloud/linkEnvironment.ts` and `useCloudLinkController.ts`.
//!
//! The app stands between two that do not trust each other's word: the service gives a challenge,
//! the machine signs it, the service makes the tunnel and says with what the machine opens it, and
//! the machine takes that. The app carries it, with the account's token on one side and its session
//! at this one machine ([`Keys`]) on the other.
//!
//! All that goes to the machine for a new link goes over one way, which nobody in between can read. If
//! there is none, nothing is sent before the person has said yes ([`Told::Unencrypted`]).
//!
//! It runs on the account's own thread: the settings may be closed, the connection to the machine
//! may go away, and an app that quits waits for it as long as it can ([`Account::finish`]). What the service has given
//! is handed to the machine or taken back. That holds also when the person signs out in between:
//! then with the token the link was made with.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hyper::body::Bytes;
use hyper::header;
use hyper::{Method, Request, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::account::{Account, Inner, SignIn, lock};
use super::refusal::Refusal;
use super::service::path_part;
use super::switch::{Known, LinkState, NO_CONFIGURE};
use super::web::{By, Sent, ask};
use crate::http::HttpError;
use crate::keys::Keys;

/// `CLOUD_LINK_REQUEST_TIMEOUT_MS`: a machine opens its tunnel before it answers.
const PATIENCE: Duration = Duration::from_mins(1);
/// What a machine says for itself is one sentence or two.
const LONGEST: usize = 600;
const TUNNEL: &str = "cloudflare_tunnel";
/// How long a protected way to the machine is looked for, all of them together, before the person is
/// asked or told: somebody waits for it.
pub(super) const LOOKS: Duration = Duration::from_secs(8);
/// How long the numbers of the machine's name are looked up after that.
const NAMES: Duration = Duration::from_secs(2);
/// How often taking a link back is tried.
const TAKES: u32 = 2;
/// How long a connection to the machine that was lost on the way is waited for.
const RETURNS: Duration = Duration::from_secs(30);
/// How long a server may hold a link before it begins with it and writes it down: `WAITS` in
/// `crates/talia-connect/src/client.rs`, and a little more. Until then "not linked" is not its last
/// word.
const HOLDS: Duration = Duration::from_secs(25);
/// The pause before a machine that did not say how it stands is asked again.
const AGAIN: Duration = Duration::from_millis(500);
/// How long a machine is asked whether its tunnel is closed. The way there may have been the tunnel.
const LAST_LOOK: Duration = Duration::from_secs(10);

/// What is being done, for a view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The service is asked for a link.
    Asking,
    /// The machine is asked to let this app link it.
    Allowing,
    /// The machine signs that it is the one.
    Signing,
    /// The service makes the tunnel.
    Making,
    /// The machine opens it.
    Opening,
    /// The machine did not take it: the service is told to forget it.
    TakingBack,
    /// The machine closes its tunnel.
    Closing,
    /// The service is told that the machine is out of the account.
    Leaving,
}

impl Step {
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Asking => "Asking Talia Connect to link this machine.",
            Self::Allowing => "Asking the machine to let this app switch it on.",
            Self::Signing => "Waiting for the machine to confirm.",
            Self::Making => "Talia Connect is making the tunnel.",
            Self::Opening => {
                "The machine is opening its tunnel. This can take a minute. The first time it downloads Cloudflare's program for it."
            }
            Self::TakingBack => "That did not work. Taking the link back.",
            Self::Closing => {
                "The machine is closing its tunnel. Until it answers, the tunnel may be open."
            }
            Self::Leaving => "The tunnel is closed. Taking this machine out of the account.",
        }
    }
}

/// Why it did not work, in people's words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// For the row.
    pub words: String,
    /// One line for a notice.
    pub short: String,
    /// The account has this many machines and may have no more: one has to go first.
    pub full: Option<u32>,
    /// What the service calls the request.
    pub trace: Option<String>,
    /// The account may go on listing the machine, which is so whatever the machine says since.
    pub listed: bool,
    /// What is left to say when the account turns out not to list it.
    pub otherwise: Option<String>,
}

/// `words` with an end, for another sentence to follow.
fn ended(words: &str) -> String {
    if words.ends_with(['.', '!', '?']) {
        words.to_owned()
    } else {
        format!("{words}.")
    }
}

impl Failure {
    fn new(words: impl Into<String>) -> Self {
        let words = words.into();
        Self {
            short: words.clone(),
            words,
            full: None,
            trace: None,
            listed: false,
            otherwise: None,
        }
    }

    /// The service may not have forgotten the machine.
    fn may_be_listed(self) -> Self {
        let words = format!("Talia Connect may still list this machine. {IN_SETTINGS}");
        Self {
            listed: true,
            otherwise: Some(self.words.clone()),
            ..self.and(&words)
        }
    }

    /// The same once the account does not list the machine. None when that was all there was.
    #[must_use]
    pub fn unlisted(self) -> Option<Self> {
        if !self.listed {
            return Some(self);
        }
        let words = self.otherwise?;
        Some(Self {
            words,
            listed: false,
            otherwise: None,
            ..self
        })
    }

    /// More that the person has to know.
    fn and(mut self, more: &str) -> Self {
        self.words = format!("{} {more}", ended(&self.words));
        self.short = format!("{} {more}", ended(&self.short));
        self
    }
}

impl From<Refusal> for Failure {
    fn from(refusal: Refusal) -> Self {
        let trace = refusal.trace().map(str::to_owned);
        let words = match &trace {
            Some(trace) => format!("{refusal} Trace ID: {trace}"),
            None => refusal.to_string(),
        };
        if let Some(most) = refusal.full {
            let machines = if most == 1 { "machine" } else { "machines" };
            let words = format!(
                "Your account already has its {most} {machines}, which is all it may have. Take \
                 one out of the account that you do not use, then turn this on again."
            );
            return Self {
                full: Some(most),
                trace,
                ..Self::new(words)
            };
        }
        Self {
            short: refusal.short().to_owned(),
            trace,
            ..Self::new(words)
        }
    }
}

/// What is told of a press, the end last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Told {
    Step(Step),
    /// With what a person should know although it went well.
    Done(Result<Option<String>, Failure>),
    /// The end as well: nothing encrypts the way to the machine, so nothing was sent. The person is
    /// asked, and their yes is another press with this address ([`Ask::Switch`]).
    Unencrypted(String),
}

const SIGN_IN_FIRST: &str = "Sign in to Talia Connect before enabling this.";
const CHANGED: &str = "Your Talia Connect sign-in changed, so the machine was not linked. Sign in \
    and turn it on again.";
const ANOTHERS: &str = "This environment is already linked to a different cloud account. Unlink it \
    before switching accounts.";
pub(super) const ELSEWHERE: &str = "This machine is linked with another service, not with Talia \
    Connect. End that link where it was made, then turn this on here.";
const NOT_ITSELF: &str = "The machine did not confirm that it is the one to be linked, so nothing \
    was linked.";
const NOT_GIVEN: &str = "Could not switch Talia Connect on";
const NOT_OVER_TAILSCALE: &str = "The machine did not answer over Tailscale, so it was not linked. \
    Check that Tailscale is on here and on the machine, or connect over SSH or HTTPS, then turn this \
    on again.";
const NO_TUNNEL: &str = "Talia Connect is not on for this machine any more.";
const NO_HOLD: &str = "The server on this machine does not hold webhooks. Update it.";
const NO_HOME: &str = "The server on this machine cannot do that. Update it, or start it without an \
    address of its own to listen on.";
const NO_UNLINK: &str = "Could not unlink the environment from cloud";
const NOT_CLOSED: &str = "The machine did not confirm that its tunnel is closed.";
/// Where a person takes a machine out of the account ([`Failure::listed`]).
const IN_SETTINGS: &str = "Take it out in Talia Connect settings.";
const NOBODY_LED: &str = "Talia Connect no longer leads anybody to it.";

/// Why a machine has done nothing, or is not known to have.
enum Not {
    /// Nothing reached it.
    Sent(String),
    /// It may have heard it: the answer was lost, or is of whatever stands before the machine.
    Heard(String),
    /// It has said no.
    Said(StatusCode, String),
}

impl Not {
    /// Only a machine that turns the request down has done nothing for sure: one that breaks off
    /// may have done a part, or go on by itself.
    fn may_be_done(&self) -> bool {
        match self {
            Self::Sent(_) => false,
            Self::Heard(_) => true,
            Self::Said(status, _) => !status.is_client_error(),
        }
    }

    /// `what` is upstream's sentence without its end.
    fn failure(&self, what: &str) -> Failure {
        let (Self::Sent(why) | Self::Heard(why) | Self::Said(_, why)) = self;
        if why.is_empty() {
            Failure::new(format!("{what}."))
        } else {
            Failure::new(format!("{what}: {why}"))
        }
    }
}

/// An error as a machine writes one (`environmentHttp.ts`).
#[derive(Deserialize)]
struct Refused {
    #[serde(rename = "_tag")]
    tag: String,
    #[serde(default)]
    message: String,
    #[serde(default, rename = "requiredPermission")]
    permission: Option<String>,
}

/// What a machine's refusal says, with this product's name: a server of T3 Code says its own.
fn words_of(refused: &Refused) -> String {
    if refused.tag == "EnvironmentScopeRequiredError" {
        let words = match refused.permission.as_deref() {
            Some("relay:configure") => NO_CONFIGURE,
            _ => "This connection needs permission to view and manage Talia Connect settings.",
        };
        return words.to_owned();
    }
    let words: String = { refused.message.chars() }
        .filter(|letter| !letter.is_control())
        .take(LONGEST)
        .collect();
    { words.replace("T3 Connect", "Talia Connect") }.replace("T3 Code", "talia")
}

/// One request to the machine that `keys` are of, and to no other.
async fn machine(keys: &Keys, path: &str, body: Option<&Value>) -> Result<Bytes, Not> {
    let sent = body.map(talia_json::stringify).unwrap_or_default();
    let mut request = Request::builder()
        .uri(path)
        // Also of nothing: a `POST` without a length is waited for.
        .header(header::CONTENT_LENGTH, sent.len());
    if path != LINK_STATE {
        request = request.method(Method::POST);
    }
    if body.is_some() {
        request = request.header(header::CONTENT_TYPE, "application/json");
    }
    let answer = keys.transfer(PATIENCE, request, sent.into(), true).await;
    let (status, body) = answer.map_err(|error| match error {
        HttpError::NotSent(why) => Not::Sent(why),
        error => Not::Heard(error.to_string()),
    })?;
    if status.is_success() {
        return Ok(body);
    }
    if let Ok(refused) = serde_json::from_slice(&body) {
        return Err(Not::Said(status, words_of(&refused)));
    }
    let words = format!("The server answered with {}.", status.as_u16());
    // Cloudflare's, when the tunnel that was the way there is gone, or a proxy's.
    Err(if status.is_server_error() {
        Not::Heard(words)
    } else {
        Not::Said(status, words)
    })
}

const LINK_STATE: &str = "/api/connect/link-state";

/// How the machine's link is.
pub(crate) async fn state(keys: &Keys) -> Known {
    let unreadable = |not: &Not| {
        let failure = not.failure("Could not read environment cloud link state");
        Known::Failed(failure.words)
    };
    let keys = &keys.pinned();
    match machine(keys, LINK_STATE, None).await {
        // An older server has no such route, or answers with its page.
        Err(Not::Said(StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED, _)) => Known::Old,
        Ok(body) => match serde_json::from_slice(&body) {
            Ok(state) => Known::Read(Box::new(LinkState::heard(state, !keys.is_plain()))),
            Err(_) if body.trim_ascii_start().starts_with(b"<") => Known::Old,
            Err(_) => unreadable(&Not::Heard("The answer cannot be read.".to_owned())),
        },
        Err(not) => unreadable(&not),
    }
}

/// `CloudPreferencesInput`: both go together, so the one that is not changed is said as it is.
fn preferences_request(publishes: bool, holds: bool) -> Value {
    json!({"publishAgentActivity": publishes, "holdWebhooksWhileOffline": holds})
}

/// Talia's own alone: both of the others stay as they are.
fn at_home_request(on: bool) -> Value {
    json!({"accountDevicesAtHome": on})
}

/// What the machine keeps for its link and a switch of its own changes.
#[derive(Clone, Copy)]
enum Kept {
    /// The service keeps webhook requests while the machine is away.
    Webhooks,
    /// The devices of the account get in at home without the tunnel.
    AtHome,
}

impl Kept {
    /// What it is on a machine that stands so.
    fn of(self, state: &LinkState) -> Option<bool> {
        match self {
            Self::Webhooks => state.hold_webhooks_while_offline,
            Self::AtHome => state.account_devices_at_home,
        }
    }

    /// What is said of a machine that knows nothing of it.
    fn unknown(self) -> Failure {
        Failure::new(match self {
            Self::Webhooks => NO_HOLD,
            Self::AtHome => NO_HOME,
        })
    }
}

/// Turns it on or off. Gives how the machine stands since.
async fn keep(keys: &Keys, what: Kept, on: bool) -> Result<LinkState, Failure> {
    let failed = "Could not update environment cloud preferences";
    let wanted = match what {
        // The port is shut also where it cannot be read how the machine stands.
        Kept::AtHome if !on => at_home_request(on),
        // Asked now: whether it publishes may have changed since the page was drawn.
        _ => match (state(keys).await, what) {
            (Known::Read(state), Kept::Webhooks) if state.is_on() => {
                preferences_request(state.publish_agent_activity, on)
            }
            (Known::Read(state), Kept::AtHome) if state.is_on() => at_home_request(on),
            (Known::Read(_), _) => return Err(Failure::new(NO_TUNNEL)),
            (Known::Failed(why), _) => return Err(Failure::new(why)),
            (Known::Old | Known::Unread, _) => return Err(what.unknown()),
        },
    };
    let keys = &keys.pinned();
    let answer = machine(keys, "/api/connect/preferences", Some(&wanted)).await;
    let answer = answer.map_err(|not| not.failure(failed))?;
    let state: LinkState = serde_json::from_slice(&answer)
        .map_err(|_| Not::Heard("The answer cannot be read.".to_owned()).failure(failed))?;
    // One that does not know the setting says yes all the same.
    if what.of(&state) == Some(on) {
        Ok(state.heard(!keys.is_plain()))
    } else {
        Err(what.unknown())
    }
}

/// Whether the machine says that its tunnel is closed. None when it cannot be asked. If the
/// connection went through that tunnel, it is asked again over the way that is found next.
async fn is_closed(keys: &Keys) -> Option<bool> {
    let asking = async {
        for _ in 0..2 {
            let number = keys.connected().await.ok()?;
            if let Known::Read(state) = state(keys).await {
                return Some(state.is_closed());
            }
            keys.lost_after(number).await;
        }
        None
    };
    let said = tokio::time::timeout(LAST_LOOK, asking).await;
    said.ok().flatten()
}

/// Whether the machine has `link`. It is asked until it answers, or [`RETURNS`] is over: whatever
/// took its last answer away may have taken the connection too. That it has none counts from `until`
/// on.
async fn has(keys: &Keys, link: &Link, until: Instant) -> bool {
    let asking = async {
        // An error says that nobody can ask any more: the client is gone.
        while keys.connected().await.is_ok() {
            match state(keys).await {
                Known::Read(state) => {
                    if !state.needs_link() && state.is_of(Some(&link.cloud_user_id)) {
                        return true;
                    }
                    if Instant::now() >= until {
                        return false;
                    }
                }
                Known::Failed(_) => {}
                Known::Old | Known::Unread => return false,
            }
            tokio::time::sleep(AGAIN).await;
        }
        false
    };
    let has_it = tokio::time::timeout(RETURNS, asking).await;
    has_it.unwrap_or(false)
}

/// `RelayEnvironmentLinkProofPayload`, as far as it is looked at here.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Signed {
    environment_id: String,
}

/// Which machine a proof is of. That it is right is for the service to find out: here it only
/// tells a wrong one before anything is made with it.
fn signed_by(proof: &str) -> Option<String> {
    let says = URL_SAFE_NO_PAD.decode(proof.split('.').nth(1)?).ok()?;
    let says: Signed = serde_json::from_slice(&says).ok()?;
    Some(says.environment_id)
}

/// `RelayEnvironmentLinkChallengeResponse`.
#[derive(Deserialize)]
struct Challenge {
    challenge: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Endpoint {
    provider_kind: String,
}

/// `RelayOkResponse`, of taking a link back.
#[derive(Deserialize)]
struct Taken {
    ok: bool,
}

/// `RelayEnvironmentLinkResponse`. No `Debug`: it opens the tunnel.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Link {
    environment_id: String,
    cloud_user_id: String,
    endpoint: Endpoint,
    endpoint_runtime: Option<Value>,
    relay_issuer: String,
    environment_credential: String,
    cloud_mint_public_key: String,
}

impl Link {
    /// `ensureLinkedEnvironmentMatches`.
    fn is_of(&self, environment_id: &str) -> Result<(), Failure> {
        if self.environment_id != environment_id {
            return Err(Failure::new(
                "Relay returned credentials for a different environment.",
            ));
        }
        if self.endpoint.provider_kind != TUNNEL {
            return Err(Failure::new(
                "Relay returned credentials for a different endpoint provider.",
            ));
        }
        Ok(())
    }
}

/// What is asked of the service. Upstream says yes to what only its phone app shows too; without a
/// server that publishes it, that means nothing.
fn wants() -> Value {
    json!({
        "notificationsEnabled": true,
        "liveActivitiesEnabled": true,
        "managedTunnelsEnabled": true,
    })
}

/// `RelayLinkProofRequest`, for a machine that this app reaches at `origin`.
fn proof_request(challenge: &str, service: &str, origin: &str) -> Value {
    let port = url::Url::parse(origin)
        .ok()
        .and_then(|url| url.port_or_known_default());
    json!({
        "challenge": challenge,
        "relayIssuer": service,
        "endpoint": {
            "httpBaseUrl": format!("{origin}/"),
            "wsBaseUrl": format!("{}/", origin.replacen("http", "ws", 1)),
            "providerKind": TUNNEL,
        },
        "origin": {"localHttpHost": "127.0.0.1", "localHttpPort": port.unwrap_or(443)},
    })
}

/// `RelayEnvironmentLinkRequest`.
fn link_request(proof: &str) -> Value {
    let mut body = json!({ "proof": proof });
    if let (Some(body), Value::Object(wants)) = (body.as_object_mut(), wants()) {
        body.extend(wants);
    }
    body
}

/// `RelayEnvironmentConfigRequest`.
fn config_request(service: &str, link: &Link) -> Value {
    json!({
        "relayUrl": service,
        "relayIssuer": link.relay_issuer,
        "cloudUserId": link.cloud_user_id,
        "environmentCredential": link.environment_credential,
        "cloudMintPublicKey": link.cloud_mint_public_key,
        "endpointRuntime": link.endpoint_runtime,
    })
}

/// What is asked of the machine and the account.
#[derive(Clone)]
pub enum Ask {
    /// How the link is.
    State,
    /// The same, after the machine has looked anew whether it is reached from outside.
    Look,
    /// To link it, or to end the link. `unencrypted`: the address of [`Told::Unencrypted`] that the
    /// person has said yes to, for a new link, should there be no protected way. They are asked anew
    /// about any other.
    Switch {
        account: Account,
        on: bool,
        unencrypted: Option<String>,
    },
    /// Whether the service keeps webhook requests while the machine is away.
    Hold { on: bool },
    /// Whether the devices of the account get to the machine at home without the tunnel.
    AtHome { on: bool },
}

impl std::fmt::Debug for Ask {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::State => out.write_str("State"),
            Self::Look => out.write_str("Look"),
            Self::Switch {
                unencrypted: Some(_),
                ..
            } => out.write_str("Switch(true, unencrypted)"),
            Self::Switch { on, .. } => write!(out, "Switch({on})"),
            Self::Hold { on } => write!(out, "Hold({on})"),
            Self::AtHome { on } => write!(out, "AtHome({on})"),
        }
    }
}

/// What comes of an [`Ask`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heard {
    State(Known),
    Told(Told),
    /// How the machine stands after an [`Ask::Hold`] or an [`Ask::AtHome`].
    Held(Result<LinkState, Failure>),
}

/// Asks, and gives `hear` all that comes of it. For a thread of the client's.
pub(crate) fn begin(keys: Keys, ask: Ask, hear: impl Fn(Heard) + Send + Sync + 'static) {
    let (account, on, unencrypted) = match ask {
        Ask::State => {
            tokio::spawn(async move { hear(Heard::State(state(&keys).await)) });
            return;
        }
        Ask::Look => {
            tokio::spawn(async move {
                // What it finds is in the state too, and one that cannot look says how it is.
                let _ = machine(&keys, "/api/connect/reachability", None).await;
                hear(Heard::State(state(&keys).await));
            });
            return;
        }
        Ask::Hold { on } => {
            tokio::spawn(async move { hear(Heard::Held(keep(&keys, Kept::Webhooks, on).await)) });
            return;
        }
        Ask::AtHome { on } => {
            tokio::spawn(async move { hear(Heard::Held(keep(&keys, Kept::AtHome, on).await)) });
            return;
        }
        Ask::Switch {
            account,
            on,
            unencrypted,
        } => (account, on, unencrypted),
    };
    let hear = Arc::new(hear);
    let tell = Arc::clone(&hear);
    if !account.switch(keys, on, unencrypted, move |told| tell(Heard::Told(told))) {
        let busy = Failure::new("This machine is being linked or unlinked already.");
        hear(Heard::Told(Told::Done(Err(busy))));
    }
}

/// Holds the machine's place among those that are being switched.
struct Turn(Arc<Inner>, String);

impl Turn {
    fn take(inner: &Arc<Inner>, id: &str) -> Option<Self> {
        let is_new = lock(&inner.switching).insert(id.to_owned());
        is_new.then(|| Self(Arc::clone(inner), id.to_owned()))
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        lock(&self.0.switching).remove(&self.1);
    }
}

type Tell = dyn Fn(Told) + Send + Sync;

impl Account {
    /// The address of the account service.
    #[must_use]
    pub fn service(&self) -> &str {
        &self.inner().asker.place.service
    }

    /// Whether this machine is being linked or unlinked.
    #[must_use]
    pub fn is_switching(&self, environment_id: &str) -> bool {
        lock(&self.inner().switching).contains(environment_id)
    }

    /// Links the machine that `keys` are of to this account, or ends its link. `tell` hears each
    /// step and then the end, whatever becomes of whoever pressed. `unencrypted` as in
    /// [`Ask::Switch`]. Does nothing, and says false, while that machine is being switched already.
    pub(crate) fn switch(
        &self,
        keys: Keys,
        on: bool,
        unencrypted: Option<String>,
        tell: impl Fn(Told) + Send + Sync + 'static,
    ) -> bool {
        let Some(place) = Turn::take(self.inner(), &keys.environment_id()) else {
            return false;
        };
        // As it is now, at the press, and not when the work begins.
        let turn = self.signed_in().ok();
        let user = match self.sign_in_state() {
            SignIn::In { user, .. } => user,
            _ => None,
        };
        self.aside(move |inner| async move {
            let tell: Box<Tell> = Box::new(tell);
            let told = if on {
                let linked =
                    inner.link(turn, user.as_deref(), &keys, unencrypted.as_deref(), &tell);
                match linked.await {
                    Ok(None) => Told::Done(Ok(None)),
                    Ok(Some(address)) => Told::Unencrypted(address),
                    Err(failure) => Told::Done(Err(failure)),
                }
            } else {
                Told::Done(inner.unlink(turn, user.as_deref(), &keys, &tell).await)
            };
            // Whoever hears the end may press again.
            drop(place);
            tell(told);
        });
        true
    }
}

/// The way that all of a new link goes over, with what the machine says there: the first of the
/// protected ones where the sign-in may link the machine, and else the one in use, for what is to be said
/// then. Without what it says: nothing encrypts that one, and the person is asked first. A number of
/// Tailscale's is never such a one: it is held to Tailscale, or not used.
pub(super) async fn way_to_link(keys: &Keys) -> Result<(Keys, Option<Known>), Failure> {
    let until = Instant::now() + LOOKS;
    let now = keys.pinned();
    // Who answers, and what it says, is asked everywhere at once. The order counts among those that
    // do. One that says who it is and nothing more ends with the time, and the next ones have been
    // heard by then.
    let ways: Vec<_> = { keys.protected().into_iter() }
        .map(|way| {
            let asked = way.clone();
            let asking = async move {
                if !asked.is_answered().await {
                    return None;
                }
                tokio::time::timeout_at(until, state(&asked)).await.ok()
            };
            (way, tokio::spawn(asking))
        })
        .collect();
    let mut in_use = None;
    for (way, asking) in ways {
        let Ok(Some(known)) = asking.await else {
            continue;
        };
        if matches!(&known, Known::Read(state) if state.goes_on_here()) {
            return Ok((way, Some(known)));
        }
        if in_use.is_none() && way.origin() == now.origin() {
            in_use = Some((way, known));
        }
    }
    if let Some((way, known)) = in_use {
        return Ok((way, Some(known)));
    }
    if !now.is_plain() {
        let known = state(&now).await;
        return Ok((now, Some(known)));
    }
    let is_at_tailscale = tokio::time::timeout(NAMES, now.is_at_tailscale()).await;
    if is_at_tailscale.unwrap_or(false) {
        return Err(Failure::new(NOT_OVER_TAILSCALE));
    }
    Ok((now.beside_tailscale(), None))
}

impl Inner {
    /// With an address when nothing was sent: nothing encrypts the way to the machine there, and that
    /// is not the one that the person has said yes to.
    async fn link(
        self: &Arc<Self>,
        turn: Option<u64>,
        user: Option<&str>,
        keys: &Keys,
        unencrypted: Option<&str>,
        tell: &Tell,
    ) -> Result<Option<String>, Failure> {
        let turn = turn.ok_or_else(|| Failure::new(SIGN_IN_FIRST))?;
        let id = &*keys.environment_id();
        let still = || self.same(turn).map_err(|_| Failure::new(CHANGED));
        tell(Told::Step(Step::Asking));
        let service = &self.asker.place.service;
        // Asked now, and not what was heard when the page was drawn. What it says of a sign-in is of
        // the one that asks, and another way may go by another: so all that needs the right goes by
        // this one, to the end.
        let (first, known) = way_to_link(keys).await?;
        let known = match known {
            Some(known) => known,
            None => {
                let address = first.origin();
                if unencrypted != Some(&*address) {
                    return Ok(Some(address));
                }
                state(&first).await
            }
        };
        match known {
            Known::Read(state) if state.is_elsewhere(service) => {
                return Err(Failure::new(ELSEWHERE));
            }
            Known::Read(state) if state.is_anothers(user) => return Err(Failure::new(ANOTHERS)),
            // Somebody else was faster.
            Known::Read(state) if !state.needs_link() => return Ok(None),
            Known::Read(state) if state.is_given_right() => {
                tell(Told::Step(Step::Allowing));
                let given = machine(&first, "/api/talia/connect-right", None).await;
                given.map_err(|not| not.failure(NOT_GIVEN))?;
                still()?;
                tell(Told::Step(Step::Asking));
            }
            Known::Read(state) if !state.linkable_here() => return Err(Failure::new(NO_CONFIGURE)),
            Known::Read(_) => {}
            Known::Failed(why) => return Err(Failure::new(why)),
            Known::Old | Known::Unread => {
                return Err(Failure::new(
                    "The server on this machine is too old to be linked from here.",
                ));
            }
        }
        let path = "/v1/client/environment-link-challenges";
        let wants = wants();
        let asked = self.as_account(turn, Method::POST, path, Some(&wants));
        let body = asked.await.or_else(|refusal| {
            still()?;
            Err(Failure::from(refusal))
        })?;
        let challenge: Challenge =
            serde_json::from_slice(&body).map_err(|_| Refusal::unreadable())?;

        tell(Told::Step(Step::Signing));
        // It names the address that it goes to.
        let wanted = proof_request(&challenge.challenge, service, &first.origin());
        let no_proof = "Could not obtain environment link proof";
        let proof = machine(&first, "/api/connect/link-proof", Some(&wanted)).await;
        let proof = proof.map_err(|not| not.failure(no_proof))?;
        let proof: String = serde_json::from_slice(&proof)
            .map_err(|_| Not::Heard("The answer cannot be read.".to_owned()).failure(no_proof))?;
        if signed_by(&proof).as_deref() != Some(id) {
            return Err(Failure::new(NOT_ITSELF));
        }
        still()?;

        tell(Told::Step(Step::Making));
        let mut token = self.token(turn, None).await.map_err(|refusal| {
            // Signed out, or no token to be had.
            still().err().unwrap_or_else(|| refusal.into())
        })?;
        let made = self.make(turn, &mut token, &proof).await;
        let (failure, named) = match made {
            Ok(link) => {
                // A connection that was lost meanwhile comes back by itself.
                let _ = tokio::time::timeout(RETURNS, keys.connected()).await;
                let failure = match link.is_of(id).and_then(|()| still()) {
                    Ok(()) => match self.hand_over(&link, &first, keys, tell).await {
                        Ok(()) => return Ok(None),
                        // It has the link and says what is not well with it.
                        Err((failure, true)) => return Err(failure),
                        Err((failure, false)) => failure,
                    },
                    Err(failure) => failure,
                };
                (failure, link.environment_id)
            }
            Err((failure, true)) => (failure, id.to_owned()),
            Err((failure, false)) => return Err(failure),
        };
        tell(Told::Step(Step::TakingBack));
        // What was made is taken back, also when it is not what was asked for.
        if self.take_out(&token, &named).await.is_ok() {
            Err(failure)
        } else {
            Err(failure.may_be_listed())
        }
    }

    /// Has the service make the link. When it does not say what became of it, there may be one: the
    /// second value.
    async fn make(
        self: &Arc<Self>,
        turn: u64,
        token: &mut String,
        proof: &str,
    ) -> Result<Link, (Failure, bool)> {
        let address = format!("{}/v1/client/environment-links", self.asker.place.service);
        let body = link_request(proof);
        let key = self.key().await;
        let mut again = true;
        loop {
            self.same(turn)
                .map_err(|_| (Failure::new(CHANGED), false))?;
            let shown = self.beside(&key, &Method::POST, &address, token);
            let by = By::Account {
                token,
                proof: shown.as_ref().ok().map(|shown| &*shown.proof),
            };
            let trust = &self.asker.trust();
            let answer = ask(trust, Method::POST, &address, by, Sent::Json(&body)).await;
            // Read also when the person has signed out by now: there is a link.
            let answer = answer.map_err(|no| (Failure::from(no.of_service()), true))?;
            if answer.is_yes() {
                let link = answer.json();
                return link.ok_or_else(|| (Refusal::unreadable().into(), true));
            }
            let refusal = self.refused(turn, shown.as_ref().map(|shown| &*shown.key), &answer);
            // Whoever is told no has nothing; one that broke off may have left something.
            let unsure = answer.status >= 500;
            let other = self.instead(turn, refusal, token.clone(), &mut again).await;
            *token = other.map_err(|refusal| (refusal.into(), unsure))?;
        }
    }

    /// Gives the link to the machine by the sign-in of `first`, which may do it. Whether the machine
    /// has it is asked over whatever way there is by then: any sign-in may. A failure comes with
    /// whether the machine has it all the same.
    async fn hand_over(
        &self,
        link: &Link,
        first: &Keys,
        keys: &Keys,
        tell: &Tell,
    ) -> Result<(), (Failure, bool)> {
        tell(Told::Step(Step::Opening));
        let config = config_request(&self.asker.place.service, link);
        let sent = Instant::now();
        let Err(not) = machine(first, "/api/connect/relay-config", Some(&config)).await else {
            return Ok(());
        };
        // The answer was lost on its way, or the machine goes on by itself. One that has answered has
        // the link by then or never.
        let until = if matches!(not, Not::Heard(_)) {
            sent + HOLDS
        } else {
            sent
        };
        let has_it = not.may_be_done() && has(keys, link, until).await;
        if has_it && matches!(not, Not::Heard(_)) {
            return Ok(());
        }
        let failure = not.failure("Could not configure environment relay access");
        Err((failure, has_it))
    }

    /// Takes the machine out of the account that `token` is of. False when it was not in it.
    async fn take_out(&self, token: &str, id: &str) -> Result<bool, Refusal> {
        let links = "/v1/client/environment-links";
        let address = format!("{}{links}/{}", self.asker.place.service, path_part(id));
        let key = self.key().await;
        let mut last = Refusal::silent();
        for _ in 0..TAKES {
            let shown = self.beside(&key, &Method::DELETE, &address, token);
            let by = By::Account {
                token,
                proof: shown.as_ref().ok().map(|shown| &*shown.proof),
            };
            let trust = &self.asker.trust();
            match ask(trust, Method::DELETE, &address, by, Sent::Nothing).await {
                Ok(answer) if answer.is_yes() => match answer.json::<Taken>() {
                    Some(taken) => return Ok(taken.ok),
                    None => last = Refusal::unreadable(),
                },
                Ok(answer) => {
                    last = Refusal::of_service(answer.status, &answer.body);
                    // Said of a request without a proof.
                    if let (Some(_), Err(unshown)) = (last.shut, &shown) {
                        last = unshown.clone();
                    }
                }
                Err(no) => last = no.of_service(),
            }
        }
        Err(last)
    }

    async fn unlink(
        self: &Arc<Self>,
        turn: Option<u64>,
        user: Option<&str>,
        keys: &Keys,
        tell: &Tell,
    ) -> Result<Option<String>, Failure> {
        let id = &*keys.environment_id();
        tell(Told::Step(Step::Closing));
        // Whose link it is decides only who is told. The machine closes the tunnel of anybody's,
        // but a link with another service is not this switch's.
        let (ours, anothers) = match state(keys).await {
            Known::Read(state) if state.is_elsewhere(&self.asker.place.service) => {
                return Err(Failure::new(ELSEWHERE));
            }
            Known::Read(state) => (state.is_of(user), state.is_anothers(user)),
            // It may be anybody's.
            _ => (false, false),
        };
        let doubt = match machine(keys, "/api/connect/unlink", None).await {
            Ok(_) => None,
            // It answers once its tunnel is closed. If that was the way there, the answer is lost;
            // and if the tunnel does not close, the service can cut it off.
            Err(not) if not.may_be_done() => Some(not),
            Err(not) => return Err(not.failure(NO_UNLINK)),
        };
        let told = match turn.filter(|_| !anothers) {
            Some(turn) => {
                // What is not closed for sure is not said to be.
                tell(Told::Step(if doubt.is_some() {
                    Step::Closing
                } else {
                    Step::Leaving
                }));
                Some(match self.token(turn, None).await {
                    Ok(token) => self.take_out(&token, id).await,
                    Err(refusal) => Err(refusal),
                })
            }
            None => None,
        };
        if let Some(not) = doubt {
            let closed = is_closed(keys).await;
            if closed != Some(true) {
                let is_open = closed == Some(false) || matches!(not, Not::Said(..));
                return in_doubt(&not, is_open, ours, told);
            }
        }
        match told {
            Some(Ok(_)) => Ok(None),
            Some(Err(refusal)) => Err(Failure {
                short: format!(
                    "Disconnected here, but Talia Connect still lists it. {IN_SETTINGS}"
                ),
                words: format!(
                    "Disconnected locally, but Talia Connect did not confirm it removed this \
                     environment: {} {IN_SETTINGS}",
                    ended(&Failure::from(refusal.clone()).words)
                ),
                full: None,
                trace: refusal.trace().map(str::to_owned),
                listed: true,
                otherwise: None,
            }),
            None if turn.is_none() => Ok(Some(
                "The account goes on listing this machine. Sign in and take it out in Talia \
                 Connect settings to free its place."
                    .to_owned(),
            )),
            None => Ok(None),
        }
    }
}

/// The end of an unlink of which the machine has not said that its tunnel is closed. `is_open`:
/// it has said that it is not. `ours`: it has said before that it is this account's; if not, it
/// may be in another one, which goes on leading people to it. `told` is what the service said,
/// where it was told.
fn in_doubt(
    not: &Not,
    is_open: bool,
    ours: bool,
    told: Option<Result<bool, Refusal>>,
) -> Result<Option<String>, Failure> {
    let failure = not.failure(NO_UNLINK);
    match told {
        Some(Ok(_)) if is_open && ours => Err(failure.and(NOBODY_LED)),
        Some(Ok(_)) if is_open => Err(failure),
        // As it is when the machine was reached through the tunnel that it has closed.
        Some(Ok(_)) if ours => Ok(Some(format!("{NOT_CLOSED} {NOBODY_LED}"))),
        // It was in this account, and is not any more.
        Some(Ok(true)) => Ok(Some(NOT_CLOSED.to_owned())),
        Some(Ok(false)) => Err(failure.and(NOT_CLOSED)),
        // How the machine stands is said by itself, and is all that is left when it is not listed.
        Some(Err(refusal)) => Err(Failure {
            otherwise: None,
            ..Failure::from(refusal).and(NOT_CLOSED).may_be_listed()
        }),
        None if is_open => Err(failure),
        None => Err(failure.and(NOT_CLOSED)),
    }
}

#[cfg(test)]
pub(super) mod bodies {
    //! For the comparison with upstream's own.
    use super::*;

    pub(in crate::connect) fn all(service: &str, origin: &str, link: &Value) -> [Value; 5] {
        let read: Link = serde_json::from_value(link.clone()).expect("a link");
        [
            wants(),
            proof_request("challenge-1", service, origin),
            link_request("proof-1"),
            config_request(service, &read),
            preferences_request(false, true),
        ]
    }
}
