//! The routes with which an app that is signed in to this server switches Talia
//! Connect on and off here (the group `connect` in `apps/server/src/cloud/http.ts`).
//! The app asks the account service for the link with its own sign-in; this
//! server says who it is, takes the link and tells how it is.
//!
//! The words are upstream's: its apps show some of them.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::extract::Request;
use axum::http::request::Parts;
use axum::http::{Method, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use talia_app::{ClientSession, Need, Registry, Want};
use talia_auth::{ConnectRight, ConnectRights, SessionCheck};
use talia_prims::timeout;

use crate::asked::Asked;
use crate::desk::{Brought, Desk, Linked, NotLinked, Offered, Pending, Runs};
use crate::feature::Shared;
use crate::files::{FileError, Files, Link, Preferences};
use crate::home::AtHome;
use crate::http::{Told, json, malformed, object, unkept};
use crate::jwt::PublicKey;
use crate::link::{Endpoint, Linker, Provider};
use crate::place::{is_here, secure};
use crate::reach::{Reach, Reached};
use crate::service::{Kind, Service, ServiceError};
use crate::web::Web;

const READ: &str = "relay:read";
const WRITE: &str = "relay:write";
const CONFIGURE: &str = "relay:configure";
const ACCESS: &str = "access:write";

/// How long the server may take to end the tunnel. Longer than it gives its
/// program.
const ENDS: Duration = Duration::from_secs(30);
/// How long the server may take to link, from what it does to what the service
/// says: the app gives up after a minute. Then it goes on by itself.
const LINKS: Duration = Duration::from_secs(50);
/// How long of that an app's link may wait for what came before it.
const WAITS: Duration = Duration::from_secs(20);

/// What the routes work with.
pub(crate) struct Clients {
    pub asked: Arc<Asked>,
    pub auth: Need<dyn SessionCheck>,
    pub rights: Want<dyn ConnectRights>,
    pub linker: Arc<Linker>,
    pub desk: Arc<Desk>,
    pub reach: Arc<Reach>,
    /// Asks whether the service is there, on a new connection each time: one that is kept can be
    /// dead without the service being out.
    pub afresh: Web,
    pub outage: crate::outage::Question,
    /// Two changes take turns, each with its way back.
    pub preferring: tokio::sync::Mutex<()>,
    /// How often the port at home was shut: an opening that is under way then is over.
    pub shuts: Arc<AtomicU64>,
    pub home: Arc<AtHome>,
    /// The account service of a test is on this machine.
    pub here: bool,
    /// The only account service that an app may link this machine with. None when the environment
    /// names one that cannot be read: then there is none.
    pub service: Option<String>,
}

/// `TrimmedNonEmptyString`.
struct Filled(String);

impl<'de> Deserialize<'de> for Filled {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let text = String::deserialize(from)?;
        let text = talia_prims::js::trim(&text);
        if text.is_empty() {
            return Err(D::Error::custom("nothing in it"));
        }
        Ok(Self(text.to_owned()))
    }
}

struct Port;

impl<'de> Deserialize<'de> for Port {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let port = f64::deserialize(from)?;
        if port.fract() == 0.0 && (1.0..=65_535.0).contains(&port) {
            Ok(Self)
        } else {
            Err(D::Error::custom("not a port"))
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WantedEndpoint {
    http_base_url: Filled,
    ws_base_url: Filled,
    provider_kind: Provider,
}

/// What an app says of this server's address is checked and then not used: this
/// server knows its own.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaidOrigin {
    #[serde(rename = "localHttpHost")]
    _host: Filled,
    #[serde(rename = "localHttpPort")]
    _port: Port,
}

/// `RelayLinkProofRequest`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProofWanted {
    challenge: String,
    relay_issuer: String,
    endpoint: WantedEndpoint,
    #[serde(rename = "origin")]
    _origin: SaidOrigin,
}

/// `RelayManagedEndpointRuntimeConfig`. Its token is only looked at: the service
/// gives this server the tunnel with its name.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Runtime {
    provider_kind: Provider,
    #[serde(rename = "connectorToken")]
    _token: Filled,
    tunnel_id: Option<Filled>,
    tunnel_name: Option<Filled>,
}

/// `RelayEnvironmentConfigRequest`. No `Debug`: it holds secrets.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Config {
    relay_url: String,
    relay_issuer: Option<String>,
    cloud_user_id: String,
    environment_credential: String,
    cloud_mint_public_key: String,
    /// It has to be said, if only that there is none.
    #[serde(deserialize_with = "Option::deserialize")]
    endpoint_runtime: Option<Runtime>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Preferred {
    publish_agent_activity: bool,
    hold_webhooks_while_offline: Option<bool>,
    /// Talia's own: whether the devices of the account reach this machine at home without the tunnel.
    account_devices_at_home: Option<bool>,
}

/// What is asked of the preferences.
#[derive(Clone, Copy, Deserialize)]
#[serde(untagged)]
enum Wanted {
    All(Preferred),
    /// Talia's own switch alone. None of upstream's preferences is read or written for it.
    #[serde(rename_all = "camelCase")]
    AtHome {
        account_devices_at_home: bool,
    },
}

impl Wanted {
    fn at_home(self) -> Option<bool> {
        match self {
            Self::All(all) => all.account_devices_at_home,
            Self::AtHome {
                account_devices_at_home,
            } => Some(account_devices_at_home),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LiveActivities {
    live_activities_enabled: bool,
}

/// `EnvironmentCloudLinkStateResult`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LinkState {
    linked: bool,
    cloud_user_id: Option<String>,
    relay_url: Option<String>,
    relay_issuer: Option<String>,
    managed_tunnel_active: bool,
    publish_agent_activity: bool,
    hold_webhooks_while_offline: bool,
    link_revoked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reachability: Option<Reached>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tunnel_hostname: Option<String>,
    /// Whether the one who asks may do all of a link.
    #[serde(skip_serializing_if = "Option::is_none")]
    linkable_here: Option<bool>,
    /// Talia's own, upstream's apps pass over it: how the one who asks could come to that.
    #[serde(skip_serializing_if = "Option::is_none")]
    connect_right: Option<ConnectRight>,
    /// Talia's own too: what to run on this machine instead.
    #[serde(skip_serializing_if = "Option::is_none")]
    connect_command: Option<String>,
    /// Talia's own too, and not there where this server cannot do it: whether the devices of the
    /// account reach it on its local network, and at which addresses they do now.
    #[serde(skip_serializing_if = "Option::is_none")]
    account_devices_at_home: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    home_addresses: Option<Vec<String>>,
}

fn told(status: StatusCode, tag: &'static str, message: impl Into<String>) -> Response {
    let message = message.into();
    json(status, &Told { tag, message })
}

fn bad(message: &str) -> Response {
    let tag = "EnvironmentHttpBadRequestError";
    told(StatusCode::BAD_REQUEST, tag, message)
}

fn conflict(message: &str) -> Response {
    let tag = "EnvironmentHttpConflictError";
    told(StatusCode::CONFLICT, tag, message)
}

/// `message` for the app, `cause` for the log.
fn failed(message: &str, cause: &dyn std::fmt::Display) -> Response {
    tracing::error!("{message} {cause}");
    let tag = "EnvironmentHttpInternalServerError";
    told(StatusCode::INTERNAL_SERVER_ERROR, tag, message)
}

/// `EnvironmentCloudEndpointUnavailableError`.
fn unavailable(message: &str, status: &Value) -> Response {
    json(
        StatusCode::SERVICE_UNAVAILABLE,
        &json!({
            "_tag": "EnvironmentCloudEndpointUnavailableError",
            "message": message,
            "endpointRuntimeStatus": status,
        }),
    )
}

const NO_ISSUER: &str = "Relay issuer must be a secure absolute HTTPS URL.";
const NOT_STARTED: &str = "Managed endpoint runtime could not be started.";
const NOT_LINKED: &str = "Link this environment to T3 Connect first.";
const NOT_WRITTEN: &str = "Could not persist environment relay configuration.";
const NOT_READ: &str = "Could not read environment relay configuration.";
const NOT_REMOVED: &str = "Could not remove environment relay configuration.";
const NOT_PREFERRED: &str = "Could not persist environment cloud preferences.";
/// It is shut in any case ([`Files::set_at_home`]).
const SHUT_FOR_NOW: &str = "The port on the local network is closed, but that could not be saved: it \
    opens again when the server next starts. Check that the machine's disk is not full, and turn it \
    off again.";
const NO_DOOR: &str = "This server was started with an address of its own to listen on, so it opens \
    no other one.";
const LETS_NOBODY_IN: &str = "Talia Connect cannot be reached, and this device is let in without it \
    for now. It can open no other way in until Talia Connect is back.";
const NO_LIVE_ACTIVITIES: &str = "Could not update T3 Connect Live Activity preferences.";

/// `status` of a tunnel, with what is known of it.
fn with_tunnel(mut status: Value, tunnel: &Offered) -> Value {
    let known = [("tunnelId", &tunnel.id), ("tunnelName", &tunnel.name)];
    for (name, value) in known {
        if let Some(value) = value {
            status[name] = json!(value);
        }
    }
    status
}

fn linked(done: Linked) -> Response {
    let runs = match done {
        Ok(None) => json!({"status": "disabled"}),
        Ok(Some(Runs { pid, tunnel })) => with_tunnel(
            json!({"status": "running", "providerKind": "cloudflare_tunnel", "pid": pid}),
            &tunnel,
        ),
        Err(why) => return not_linked(why),
    };
    let done = json!({"ok": true, "endpointRuntimeStatus": runs});
    json(StatusCode::OK, &done)
}

fn not_linked(why: NotLinked) -> Response {
    match why {
        NotLinked::AnotherAccount => conflict(
            "This environment is already linked to a different cloud account. Unlink it before \
             switching accounts.",
        ),
        NotLinked::Superseded => {
            conflict("The managed tunnel configuration changed during registration.")
        }
        NotLinked::Busy => conflict(
            "This machine is still busy with an earlier change of Talia Connect, so this link is \
             not used. Link it again in a minute.",
        ),
        NotLinked::StillOpen => failed(
            "The tunnel before this one does not close, so this link is not used. Restart talia, \
             then link this machine again.",
            &"Its program does not end.",
        ),
        NotLinked::Overdue => failed(
            "Talia Connect has not answered in time. This machine is linked and goes on opening \
             its tunnel by itself.",
            &"The app does not wait longer.",
        ),
        NotLinked::Unconfirmed => unavailable(
            "Managed endpoint origin could not be confirmed.",
            &json!({"status": "disabled"}),
        ),
        NotLinked::Service(error) => refused(&error),
        NotLinked::NotStarted {
            failure,
            why,
            tunnel,
        } => {
            let status = json!({
                "status": "failed",
                "providerKind": "cloudflare_tunnel",
                "failure": failure,
                "reason": why,
            });
            unavailable(NOT_STARTED, &with_tunnel(status, &tunnel))
        }
        NotLinked::File(error) => failed(NOT_WRITTEN, &error),
        NotLinked::Own(why) => failed(NOT_WRITTEN, &why),
    }
}

/// What the service said, which here is said in talia's words: an app shows it.
fn refused(error: &ServiceError) -> Response {
    let (status, tag) = match error.kind {
        _ if error.forbidden => (StatusCode::FORBIDDEN, "EnvironmentHttpForbiddenError"),
        Kind::Refused => (StatusCode::BAD_REQUEST, "EnvironmentHttpBadRequestError"),
        Kind::Unknown => (StatusCode::UNAUTHORIZED, "EnvironmentHttpUnauthorizedError"),
        Kind::Later => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "EnvironmentHttpInternalServerError",
        ),
    };
    told(status, tag, error.to_string())
}

/// Does `work` whether or not the client waits for it.
async fn to_the_end(work: impl Future<Output = Response> + Send + 'static) -> Response {
    let done = tokio::spawn(work).await;
    done.unwrap_or_else(|error| failed("The work was given up.", &error))
}

/// The link, if one can be read. Another takes the place of a damaged one.
fn link_of(files: &Files) -> Result<Option<Link>, FileError> {
    match files.link() {
        Err(error) if error.damaged => Ok(None),
        link => link,
    }
}

impl Config {
    /// The link in it, or the first thing that is wrong with it.
    fn checked(self, here: bool) -> Result<Brought, Response> {
        let service = secure(&self.relay_url, here);
        let service =
            service.ok_or_else(|| bad("Relay URL must be a secure absolute HTTPS URL."))?;
        let issuer = match &self.relay_issuer {
            Some(issuer) => secure(issuer, here).ok_or_else(|| bad(NO_ISSUER))?,
            None => service.clone(),
        };
        let is_blank = |text: &str| talia_prims::js::trim(text).is_empty();
        if is_blank(&self.environment_credential) {
            return Err(bad("Relay environment credential is required."));
        }
        if is_blank(&self.cloud_user_id) {
            return Err(bad("Cloud user id is required."));
        }
        let key = self.cloud_mint_public_key.replace("\\n", "\n");
        if PublicKey::from_pem(&key).is_none() {
            return Err(bad(
                "Cloud mint public key must be a valid Ed25519 public key.",
            ));
        }
        let tunnel = match self.endpoint_runtime {
            Some(runtime) if runtime.provider_kind != Provider::CloudflareTunnel => {
                let status =
                    json!({"status": "unsupported", "providerKind": runtime.provider_kind});
                return Err(unavailable(NOT_STARTED, &status));
            }
            runtime => runtime.map(|runtime| Offered {
                id: runtime.tunnel_id.map(|id| id.0),
                name: runtime.tunnel_name.map(|name| name.0),
            }),
        };
        Ok(Brought {
            service,
            issuer,
            user: self.cloud_user_id,
            credential: self.environment_credential,
            service_key: key,
            tunnel,
        })
    }
}

/// What is read of a request that may do what it asks for.
type Allowed<T> = Result<(T, ClientSession), Response>;

impl Clients {
    /// The client first, then what it says, then whether it may, as upstream.
    async fn allowed<T>(
        &self,
        parts: &Parts,
        said: impl Future<Output = Result<T, Response>>,
        scope: &'static str,
    ) -> Allowed<T> {
        let session = self.auth.get().authenticate(parts).await?;
        let said = said.await?;
        if session.has_scope(scope) {
            return Ok((said, session));
        }
        Err(self.lacks(scope))
    }

    fn lacks(&self, scope: &'static str) -> Response {
        // `requiredScope` names what a client of an older server knows.
        let older = if scope == CONFIGURE { WRITE } else { scope };
        let trace = self.asked.env.uuids.v4().replace('-', "");
        json(
            StatusCode::FORBIDDEN,
            &json!({
                "_tag": "EnvironmentScopeRequiredError",
                "code": "insufficient_scope",
                "requiredScope": older,
                "requiredPermission": scope,
                "traceId": trace,
            }),
        )
    }

    async fn sent<T: DeserializeOwned>(&self, request: Request, scope: &'static str) -> Allowed<T> {
        let (parts, body) = request.into_parts();
        let said = async {
            let object = object(&parts, body).await?;
            serde_json::from_value(Value::Object(object)).map_err(|_| malformed())
        };
        self.allowed(&parts, said, scope).await
    }

    /// A request in which nothing is said.
    async fn asks(&self, request: Request, scope: &'static str) -> Result<ClientSession, Response> {
        let (parts, _) = request.into_parts();
        let allowed = self.allowed(&parts, async { Ok(()) }, scope).await;
        allowed.map(|((), session)| session)
    }

    async fn on_files<T: Send + 'static>(
        &self,
        message: &str,
        work: impl FnOnce(&Files, &Desk) -> Result<T, FileError> + Send + 'static,
    ) -> Result<T, Response> {
        let (files, desk) = (self.asked.files.clone(), Arc::clone(&self.desk));
        let done = tokio::task::spawn_blocking(move || work(&files, &desk)).await;
        done.map_err(|error| failed(message, &error))?
            .map_err(|error| failed(message, &error))
    }

    /// Refuses a link with another account service than this talia's. Upstream takes any: an app of
    /// upstream's that is signed in to its maker's service would link this machine there, in place
    /// of Talia Connect. One that this machine is linked with already may renew its link.
    ///
    /// Who may come in over the link is asked of its `issuer`, which is the service's own address.
    async fn is_ours(&self, service: &str, issuer: &str) -> Result<(), Response> {
        let ours = self.service.as_deref() == Some(service) || (self.here && is_here(service));
        if ours && issuer == service {
            return Ok(());
        }
        let link = self.on_files(NOT_READ, |files, _| link_of(files)).await?;
        let same = |link: Link| {
            link.service == service && secure(&link.issuer, self.here).as_deref() == Some(issuer)
        };
        if link.is_some_and(same) {
            return Ok(());
        }
        Err(bad(&match &self.service {
            Some(own) => format!(
                "An app can link this machine only with the account service {own}. For another \
                 one, start its server with the TALIA_CONNECT_ variables of that service."
            ),
            None => "An app cannot link this machine: the TALIA_CONNECT_ variables of its server \
                     are not complete."
                .to_owned(),
        }))
    }

    async fn link_proof(&self, request: Request) -> Result<Response, Response> {
        let (wanted, _): (ProofWanted, _) = self.sent(request, CONFIGURE).await?;
        // Before the service gets a proof with which it takes the machine in.
        let service = secure(&wanted.relay_issuer, self.here).ok_or_else(|| bad(NO_ISSUER))?;
        self.is_ours(&service, &service).await?;
        let endpoint = Endpoint {
            http_base_url: wanted.endpoint.http_base_url.0,
            ws_base_url: wanted.endpoint.ws_base_url.0,
            provider_kind: wanted.endpoint.provider_kind,
        };
        let proof = self
            .linker
            .link_proof(&wanted.relay_issuer, &wanted.challenge, &endpoint);
        match proof.await {
            Ok(Some(proof)) => Ok(unkept(json(StatusCode::OK, &proof))),
            Ok(None) => Err(bad("Invalid managed endpoint origin.")),
            Err(error) => {
                let message = "Could not generate environment link proof.";
                Err(failed(message, &error))
            }
        }
    }

    async fn relay_config(&self, request: Request) -> Result<Response, Response> {
        let (config, _): (Config, _) = self.sent(request, CONFIGURE).await?;
        let brought = config.checked(self.here)?;
        self.is_ours(&brought.service, &brought.issuer).await?;
        let clock = self.asked.env.clock.as_ref();
        let times = [WAITS, LINKS].map(|long| clock.monotonic() + long);
        let pending = self.on_files(NOT_WRITTEN, move |files, desk| {
            desk.bring(files, brought, times)
        });
        // The keeper goes on when this is dropped.
        let Pending { id, mut answer } = pending.await?;
        let done = match timeout(clock, WAITS, &mut answer).await {
            Some(done) => done,
            None if self.desk.withdraw(id) => Ok(Err(NotLinked::Busy)),
            None => answer.await,
        };
        match done {
            Ok(done) => Ok(linked(done)),
            Err(_) => Err(failed(NOT_WRITTEN, &"The server is stopping.")),
        }
    }

    async fn state(&self) -> Result<LinkState, Response> {
        let (link, preferences, at_home) = self
            .on_files(NOT_READ, |files, _| {
                let link = link_of(files)?;
                // What cannot be read lets nobody in.
                let at_home = link.is_some() && files.is_at_home().unwrap_or(false);
                // Nor is anything done by those: without them it is still said what is open.
                let preferences = files.preferences().unwrap_or_else(|error| {
                    tracing::warn!("{error}");
                    Preferences::default()
                });
                Ok((link, preferences, at_home))
            })
            .await?;
        let reachability = self.reach.latest(link.as_ref());
        // Also one whose link is gone and whose program is not.
        let managed_tunnel_active =
            link.as_ref().is_some_and(|link| link.tunnel.is_some()) || self.reach.is_held();
        // It is told once the tunnel is open, before any check has passed.
        let is_open = self.reach.program(link.as_ref());
        let is_open = is_open.is_some_and(|program| program.connected);
        let state = LinkState {
            linked: link.is_some(),
            cloud_user_id: None,
            relay_url: None,
            relay_issuer: None,
            managed_tunnel_active,
            publish_agent_activity: preferences.publish_agent_activity,
            hold_webhooks_while_offline: preferences.hold_webhooks_while_offline,
            link_revoked: link.as_ref().is_some_and(|link| link.revoked),
            reachability,
            tunnel_hostname: None,
            linkable_here: None,
            connect_right: None,
            connect_command: None,
            account_devices_at_home: None,
            home_addresses: None,
        };
        let Some(link) = link else {
            return Ok(state);
        };
        let can = link.tunnel.is_some() && self.home.door().is_some();
        Ok(LinkState {
            account_devices_at_home: can.then_some(at_home),
            home_addresses: can.then(|| self.home.addresses()),
            cloud_user_id: Some(link.user),
            relay_url: Some(link.service),
            relay_issuer: Some(link.issuer),
            tunnel_hostname: link.host.filter(|_| is_open),
            ..state
        })
    }

    async fn link_state(&self, request: Request) -> Result<Response, Response> {
        let session = self.asks(request, READ).await?;
        let connect_right = match self.rights.get() {
            Some(rights) => rights.connect_right(&session.session_id).await,
            None => None,
        };
        let command = (self.reach.name)("`talia connect`");
        let state = LinkState {
            // Linking also writes what is preferred.
            linkable_here: Some(session.has_scope(CONFIGURE) && session.has_scope(WRITE)),
            connect_right,
            connect_command: Some(command.trim_matches('`').to_owned()),
            ..self.state().await?
        };
        Ok(json(StatusCode::OK, &state))
    }

    async fn reachability(&self, request: Request) -> Result<Response, Response> {
        self.asks(request, READ).await?;
        Ok(json(StatusCode::OK, &self.reach.check().await))
    }

    async fn unlink(&self, request: Request) -> Result<Response, Response> {
        self.asks(request, WRITE).await?;
        let clock = self.asked.env.clock.as_ref();
        let lock = self.asked.files.lock_to_end(clock).await;
        let end = self.on_files(NOT_REMOVED, move |files, desk| desk.unlink(files, lock));
        let (end, request) = end.await?;
        if let Some(request) = request {
            // Nobody waits for it: the request is at an end without it.
            let linker = Arc::clone(&self.linker);
            tokio::spawn(async move { linker.withdraw(&request).await });
        }
        let followed = self.desk.follows(end);
        let ended = timeout(clock, ENDS, followed).await;
        ended.ok_or_else(|| failed(NOT_REMOVED, &"The tunnel is still open."))?;
        let status = json!({"status": "disabled"});
        let done = json!({"ok": true, "endpointRuntimeStatus": status});
        Ok(json(StatusCode::OK, &done))
    }

    /// Asks the service of `link` something about this machine.
    fn service<'a>(&'a self, link: &'a Link) -> Service<'a> {
        Service {
            web: &self.linker.web,
            address: &link.service,
        }
    }

    async fn hold(&self, hold: bool) -> Result<(), Response> {
        let message = "Could not update T3 Connect webhook settings.";
        let link = self.on_files(NOT_READ, |files, _| link_of(files)).await?;
        let link = link.ok_or_else(|| bad(NOT_LINKED))?;
        let asked = self.service(&link);
        let machine = self.linker.machine(&link);
        let asked = asked.hold_webhooks(&machine, hold).await;
        asked.map_err(|error| failed(message, &error))
    }

    /// Unless the link was ended since `unlinks`: nothing of it may come back.
    async fn write(&self, preferences: Preferences, unlinks: u64) -> Result<(), Response> {
        let written = self.on_files(NOT_PREFERRED, move |files, desk| {
            desk.unless_ended(files, unlinks, |files| files.set_preferences(preferences))
        });
        if written.await? {
            Ok(())
        } else {
            Err(bad(NOT_LINKED))
        }
    }

    /// All of `wanted`, or nothing of it.
    async fn prefer(&self, wanted: Wanted) -> Result<(), Response> {
        // Before all else, and whatever else goes on or cannot be read.
        if wanted.at_home() == Some(false) {
            self.shut_at_home().await?;
            if matches!(wanted, Wanted::AtHome { .. }) {
                return Ok(());
            }
        }
        let shuts = self.shuts.load(Ordering::SeqCst);
        let _one = self.preferring.lock().await;
        let wanted = match wanted {
            Wanted::All(wanted) => wanted,
            Wanted::AtHome { .. } => {
                let unlinks = self.on_files(NOT_PREFERRED, |files, desk| {
                    desk.with_ends(files, |_| Ok(()))
                });
                let ((), unlinks) = unlinks.await?;
                return self.let_in_at_home(unlinks, shuts).await;
            }
        };
        let message = "Could not read environment cloud preferences.";
        let before = self.on_files(message, |files, desk| {
            desk.with_ends(files, Files::preferences)
        });
        let (before, unlinks) = before.await?;
        let publish = Preferences {
            publish_agent_activity: wanted.publish_agent_activity,
            ..before
        };
        self.write(publish, unlinks).await?;
        let done = self.prefer_to_hold(wanted, (before, publish), unlinks);
        done.await?;
        if wanted.account_devices_at_home == Some(true) {
            let opened = self.let_in_at_home(unlinks, shuts).await;
            if opened.is_err() {
                let _ = self.write(before, unlinks).await;
            }
            return opened;
        }
        Ok(())
    }

    /// Turns the switch for the devices of the account at home (`home.rs`) off. It waits for nobody.
    async fn shut_at_home(&self) -> Result<(), Response> {
        self.shuts.fetch_add(1, Ordering::SeqCst);
        self.on_files(SHUT_FOR_NOW, |files, _| files.set_at_home(false).map(drop))
            .await
    }

    /// Turns it on, unless the link was ended since `unlinks`. Where somebody turned it off after
    /// `shuts` it stays off, and the answer says so.
    async fn let_in_at_home(&self, unlinks: u64, shuts: u64) -> Result<(), Response> {
        if self.home.door().is_none() {
            return Err(bad(NO_DOOR));
        }
        let count = Arc::clone(&self.shuts);
        let done = self.on_files(NOT_PREFERRED, move |files, desk| {
            let is_shut = || count.load(Ordering::SeqCst) != shuts;
            let mut has_link = false;
            let is_same = desk.unless_ended(files, unlinks, |files| {
                has_link = is_shut() || files.set_at_home(true)?;
                // One that came meanwhile may have found nothing to take away.
                if is_shut() {
                    files.set_at_home(false)?;
                }
                Ok(())
            })?;
            Ok(is_same && has_link)
        });
        if done.await? {
            Ok(())
        } else {
            Err(bad(NOT_LINKED))
        }
    }

    async fn prefer_to_hold(
        &self,
        wanted: Preferred,
        (before, publish): (Preferences, Preferences),
        unlinks: u64,
    ) -> Result<(), Response> {
        let Some(hold) = wanted.hold_webhooks_while_offline else {
            return Ok(());
        };
        let both = Preferences {
            hold_webhooks_while_offline: hold,
            ..publish
        };
        let done = match self.hold(hold).await {
            Ok(()) => {
                let written = self.write(both, unlinks).await;
                if written.is_err() && before.hold_webhooks_while_offline != hold {
                    // What stands in the way of this is in the log.
                    let _ = self.hold(before.hold_webhooks_while_offline).await;
                }
                written
            }
            refused => refused,
        };
        if done.is_err() {
            let _ = self.write(before, unlinks).await;
        }
        done
    }

    async fn preferences(self: Arc<Self>, request: Request) -> Result<Response, Response> {
        let (wanted, session): (Wanted, _) = self.sent(request, WRITE).await?;
        // It opens a way in, so it takes more to turn it on than off.
        if wanted.at_home() == Some(true) {
            if !session.has_scope(ACCESS) {
                return Err(self.lacks(ACCESS));
            }
            if session.lets_nobody_in() {
                return Err(told(
                    StatusCode::FORBIDDEN,
                    "EnvironmentHttpForbiddenError",
                    LETS_NOBODY_IN,
                ));
            }
        }
        Ok(to_the_end(async move {
            let state = match self.prefer(wanted).await {
                Ok(()) => self.state().await,
                Err(refusal) => Err(refusal),
            };
            state.map_or_else(|refusal| refusal, |state| json(StatusCode::OK, &state))
        })
        .await)
    }

    async fn live_activities(&self, request: Request) -> Result<Response, Response> {
        let (wanted, _): (LiveActivities, _) = self.sent(request, WRITE).await?;
        let link = self.on_files(NO_LIVE_ACTIVITIES, |files, _| link_of(files));
        let ok = match link.await?.filter(|link| !link.revoked) {
            Some(link) => {
                let (service, machine) = (self.service(&link), self.linker.machine(&link));
                let asked = service.live_activities(&machine, wanted.live_activities_enabled);
                let asked = asked.await;
                asked.map_err(|error| failed(NO_LIVE_ACTIVITIES, &error))?
            }
            None => false,
        };
        Ok(json(StatusCode::OK, &json!({"ok": ok})))
    }
}

fn either(answer: Result<Response, Response>) -> Response {
    answer.unwrap_or_else(|refusal| refusal)
}

pub(crate) fn register(app: &mut Registry, shared: &Shared) {
    macro_rules! route {
        ($verb:ident $method:ident, $path:literal, $handler:ident) => {
            let shared = shared.clone();
            let handler = $method(move |request: Request| async move {
                match shared.clients() {
                    Some(clients) => either(clients.$handler(request).await),
                    None => failed("Talia Connect does not work.", &"It did not start."),
                }
            });
            app.http(Method::$verb, concat!("/api/connect/", $path), handler);
        };
    }
    route!(POST post, "link-proof", link_proof);
    route!(POST post, "relay-config", relay_config);
    route!(GET get, "link-state", link_state);
    route!(POST post, "reachability", reachability);
    route!(POST post, "unlink", unlink);
    route!(POST post, "preferences", preferences);
    route!(POST post, "live-activity-preference", live_activities);
}
