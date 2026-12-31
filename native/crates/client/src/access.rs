//! Letting other devices in: pairing links, the list of devices, revoking: the requests, and what
//! their answers mean.
//!
//! The requests are plain HTTP with this session (`/api/auth/…`), the list is the stream
//! `subscribeAuthAccess`. Words, order and labels as the web app's
//! (`settings/AuthorizedClientsSettings.tsx`, `ConnectionsSettings.logic.ts`, `timestampFormat.ts`,
//! `packages/shared/src/authScopeOptions.ts`).
//!
//! A pairing code lets in whoever has it, until it is used or five minutes are over: it travels as a
//! [`Secret`], which no `Debug` output shows.

use std::net::{Ipv4Addr, Ipv6Addr};

use serde_json::{Value, json};
use url::{Host, Url};

use crate::client::NOT_REACHED;
use crate::connect_devices::{Request, SUBJECT, Trusted};
use crate::http::{self, HttpError};
use crate::keys::Keys;
use crate::rpc::Refusal;
use crate::time::{self, Millis};

/// The stream of who has access. Needs `access:read`.
pub const SUBSCRIBE: &str = "subscribeAuthAccess";

/// `_tag` of a refusal by the server: it has no words of its own that a person can use.
pub const REFUSED: &str = "Refused";

/// How long the server's pairing links hold when nothing else is asked for (`CODE_TTL`).
pub const LINK_LIFETIME: Millis = 5 * 60_000;

/// To see the list.
pub const READ: &str = "access:read";
/// To make links and to revoke.
pub const WRITE: &str = "access:write";

/// To set up Talia Connect for the machine.
pub const RELAY_CONFIGURE: &str = "relay:configure";
const TERMINAL_READ: &str = "terminal:read";
const TERMINAL_OPERATE: &str = "terminal:operate";

/// Text that is not shown by `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    /// The text itself: only for the screen and the clipboard.
    #[must_use]
    pub fn reveal(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("Secret(..)")
    }
}

/// A scope with what the dialog of a new link says of it.
pub struct ScopeOption {
    pub scope: &'static str,
    pub title: &'static str,
    pub description: &'static str,
}

const fn option(
    scope: &'static str,
    title: &'static str,
    description: &'static str,
) -> ScopeOption {
    ScopeOption {
        scope,
        title,
        description,
    }
}

/// In the order of the web app's list.
pub const SCOPES: &[ScopeOption] = &[
    option(
        "orchestration:read",
        "View environment",
        "Read threads, status, checkpoints, and configuration.",
    ),
    option(
        "orchestration:operate",
        "Operate tasks",
        "Start, update, and stop tasks.",
    ),
    option(
        "settings:write",
        "Change environment settings",
        "Edit environment preferences and keybindings.",
    ),
    option(
        "providers:manage",
        "Manage providers",
        "Configure, install, sign in to, and update providers and usage sources.",
    ),
    option(
        "environment:maintain",
        "Maintain environment",
        "Update the server and control environment processes.",
    ),
    option(
        "preview:operate",
        "Control previews",
        "Open browser previews and host browser automation.",
    ),
    option(
        "diagnostics:read",
        "View diagnostics and usage",
        "Read process diagnostics, resource history, and usage totals.",
    ),
    option(
        TERMINAL_READ,
        "View terminals",
        "Read existing terminal output and status.",
    ),
    option(
        TERMINAL_OPERATE,
        "Use terminals",
        "Create terminals and send input to running shells.",
    ),
    option(
        "source-control:write",
        "Change source control",
        "Commit, push, manage branches and repositories, and change pull requests.",
    ),
    option(
        "filesystem:read",
        "Read files",
        "Browse host files, search workspaces, and inspect local changes.",
    ),
    option(
        "filesystem:write",
        "Write files",
        "Edit workspace files and save plans to disk.",
    ),
    option(
        READ,
        "View access",
        "Inspect pairing links and authorized clients.",
    ),
    option(
        WRITE,
        "Manage access",
        "Issue and revoke credentials for other clients.",
    ),
    option(
        "relay:read",
        "View relay",
        "Inspect managed relay connectivity.",
    ),
    option(
        "relay:write",
        "Manage relay",
        "Update relay preferences or unlink Talia Connect.",
    ),
    option(
        RELAY_CONFIGURE,
        "Configure relay (admin)",
        "Set up or replace Talia Connect, including its trusted pairing credential issuer.",
    ),
];

/// What the dialog says under a ticked scope that needs a warning.
#[must_use]
pub fn warning(scope: &str) -> Option<&'static str> {
    match scope {
        TERMINAL_OPERATE => Some(
            "Terminal commands can read or change files within the server account\u{2019}s permissions.",
        ),
        RELAY_CONFIGURE => Some("This client can change who can issue pairing credentials."),
        _ => None,
    }
}

const READ_ONLY: [&str; 4] = [
    "orchestration:read",
    "filesystem:read",
    "diagnostics:read",
    TERMINAL_READ,
];

/// `AuthStandardClientScopes`: every scope but the relay's administration.
fn standard_scopes() -> impl Iterator<Item = &'static str> {
    SCOPES
        .iter()
        .map(|option| option.scope)
        .filter(|scope| *scope != RELAY_CONFIGURE)
}

/// How much a session may do, seen from what `talia pair` gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Extent {
    /// A standard scope is missing: somebody made it for less.
    Less,
    /// Every standard scope, and not the relay's administration.
    Standard,
    Every,
}

#[must_use]
pub fn extent(allowed: &[String]) -> Extent {
    let has = |scope: &str| allowed.iter().any(|one| one == scope);
    if !standard_scopes().all(has) {
        Extent::Less
    } else if has(RELAY_CONFIGURE) {
        Extent::Every
    } else {
        Extent::Standard
    }
}

/// The scopes a new link can carry: those this session has, in the list's order.
#[must_use]
pub fn delegatable(allowed: &[String]) -> Vec<&'static str> {
    { SCOPES.iter().map(|option| option.scope) }
        .filter(|scope| allowed.iter().any(|has| has == scope))
        .collect()
}

/// The two presets of the dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    ReadOnly,
    Standard,
}

impl Preset {
    /// The preset's scopes, of those that can be given.
    #[must_use]
    pub fn scopes(self, allowed: &[String]) -> Vec<&'static str> {
        let can = delegatable(allowed);
        let wanted: Vec<&str> = match self {
            Self::ReadOnly => READ_ONLY.to_vec(),
            Self::Standard => standard_scopes().collect(),
        };
        wanted
            .into_iter()
            .filter_map(|scope| can.iter().find(|one| **one == scope).copied())
            .collect()
    }

    /// The preset the choice is, if it is one.
    #[must_use]
    pub fn of(selected: &[&str], allowed: &[String]) -> Option<Self> {
        [Self::ReadOnly, Self::Standard].into_iter().find(|preset| {
            let scopes = preset.scopes(allowed);
            !scopes.is_empty()
                && scopes.len() == selected.len()
                && selected.iter().all(|one| scopes.contains(one))
        })
    }

    /// The line under "Permissions".
    #[must_use]
    pub fn said(preset: Option<Self>) -> &'static str {
        match preset {
            Some(Self::ReadOnly) => {
                "View threads, files, diagnostics, and terminals without making changes."
            }
            Some(Self::Standard) => {
                "Full client access to threads, terminals, settings, and source control."
            }
            None => "Custom permission selection.",
        }
    }
}

/// Ticks or unticks a scope. Using terminals takes seeing them.
pub fn toggle(selected: &mut Vec<&'static str>, scope: &'static str, on: bool) {
    selected.retain(|one| *one != scope);
    if on {
        selected.push(scope);
        if scope == TERMINAL_OPERATE && !selected.contains(&TERMINAL_READ) {
            selected.push(TERMINAL_READ);
        }
    } else if scope == TERMINAL_READ {
        selected.retain(|one| *one != TERMINAL_OPERATE);
    }
}

/// An open pairing link as the server lists it. Its code is not in the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub id: String,
    pub label: Option<String>,
    pub scopes: Vec<String>,
    pub created: Millis,
    pub expires: Millis,
}

/// A device that may in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub session_id: String,
    pub name: String,
    pub kind: DeviceKind,
    /// The kind, the system, the browser and the address, as far as they are known.
    pub details: Vec<String>,
    pub scopes: Vec<String>,
    pub issued: Millis,
    pub last_connected: Option<Millis>,
    pub connected: bool,
    /// This app.
    pub current: bool,
    /// It came in through Talia Connect: revoking it ends the server's trust in the device.
    pub through_connect: bool,
    /// The machine lets it in although Talia Connect cannot be reached, until then at most.
    pub let_in_until: Option<Millis>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    Desktop,
    Mobile,
    Tablet,
    Bot,
    Unknown,
}

impl Device {
    /// Connected now, which this app is by itself.
    #[must_use]
    pub fn live(&self) -> bool {
        self.current || self.connected
    }

    /// The line under the name.
    #[must_use]
    pub fn last_seen(&self, now: Millis) -> String {
        match self.last_connected {
            _ if self.live() => "Active now".to_owned(),
            Some(then) => match elapsed(then, now).as_str() {
                JUST_NOW => "Last seen just now".to_owned(),
                ago => format!("Last seen {ago} ago"),
            },
            None => "Not connected yet".to_owned(),
        }
    }
}

/// Who has access, folded from the stream.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Access {
    /// The newest first.
    pub links: Vec<Link>,
    /// This app first, then the connected, then the newest.
    pub devices: Vec<Device>,
    /// The devices of Talia Connect that wait to be let in, the one that waits longest first, so
    /// that a new one moves none of them.
    pub requests: Vec<Request>,
    /// The devices of Talia Connect that are trusted. None for a server that does not know them.
    pub trusted: Option<Vec<Trusted>>,
}

fn words(value: &Value, key: &str) -> Option<String> {
    value[key]
        .as_str()
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn moment(value: &Value, key: &str) -> Option<Millis> {
    value[key].as_str().and_then(time::millis)
}

/// `permissions` has all, `scopes` only the names older clients know.
fn scopes_of(value: &Value) -> Vec<String> {
    let list = value["permissions"]
        .as_array()
        .or_else(|| value["scopes"].as_array());
    list.into_iter()
        .flatten()
        .filter_map(|one| one.as_str().map(str::to_owned))
        .collect()
}

fn link(value: &Value) -> Option<Link> {
    // A device that waits to be let in, which is no link to share: see `Request`.
    if value.get("connectDeviceRequest").is_some() {
        return None;
    }
    Some(Link {
        id: words(value, "id")?,
        label: words(value, "label"),
        scopes: scopes_of(value),
        created: moment(value, "createdAt").unwrap_or_default(),
        expires: moment(value, "expiresAt")?,
    })
}

fn device(value: &Value) -> Option<Device> {
    let client = &value["client"];
    let kind = match client["deviceType"].as_str() {
        Some("desktop") => DeviceKind::Desktop,
        Some("mobile") => DeviceKind::Mobile,
        Some("tablet") => DeviceKind::Tablet,
        Some("bot") => DeviceKind::Bot,
        _ => DeviceKind::Unknown,
    };
    let kind_said = match kind {
        DeviceKind::Desktop => Some("Desktop"),
        DeviceKind::Mobile => Some("Mobile"),
        DeviceKind::Tablet => Some("Tablet"),
        DeviceKind::Bot => Some("Bot"),
        DeviceKind::Unknown => None,
    };
    let details = { kind_said.map(str::to_owned).into_iter() }
        .chain(
            ["os", "browser", "ipAddress"]
                .into_iter()
                .filter_map(|key| words(client, key)),
        )
        .collect();
    let name = words(client, "label")
        .or_else(|| words(client, "browser"))
        .or_else(|| words(client, "os"))
        .or_else(|| words(value, "subject"))
        .unwrap_or_default();
    Some(Device {
        session_id: words(value, "sessionId")?,
        name,
        kind,
        details,
        scopes: scopes_of(value),
        issued: moment(value, "issuedAt").unwrap_or_default(),
        last_connected: moment(value, "lastConnectedAt"),
        connected: value["connected"].as_bool().unwrap_or_default(),
        current: value["current"].as_bool().unwrap_or_default(),
        through_connect: value["subject"] == SUBJECT,
        let_in_until: moment(value, "connectOutageUntil"),
    })
}

impl Access {
    /// Takes one event of the stream.
    pub fn apply(&mut self, event: &Value) {
        let payload = &event["payload"];
        match event["type"].as_str() {
            Some("snapshot") => {
                let list = |key: &str| payload[key].as_array().into_iter().flatten();
                self.links = list("pairingLinks").filter_map(link).collect();
                self.devices = list("clientSessions").filter_map(device).collect();
                self.requests = list("pairingLinks").filter_map(Request::read).collect();
                let trusted = payload["connectDevices"].as_array();
                self.trusted = trusted.map(|all| all.iter().filter_map(Trusted::read).collect());
            }
            Some("pairingLinkUpserted") => {
                if let Some(new) = link(payload) {
                    self.links.retain(|one| one.id != new.id);
                    self.links.push(new);
                }
                if let Some(new) = Request::read(payload) {
                    self.requests.retain(|one| one.id != new.id);
                    self.requests.push(new);
                }
            }
            Some("pairingLinkRemoved") => {
                let id = payload["id"].as_str();
                self.links.retain(|one| Some(one.id.as_str()) != id);
                self.requests.retain(|one| Some(one.id.as_str()) != id);
            }
            Some("clientUpserted") => {
                if let Some(new) = device(payload) {
                    self.devices.retain(|one| one.session_id != new.session_id);
                    self.devices.push(new);
                }
            }
            Some("clientRemoved") => {
                let id = payload["sessionId"].as_str();
                self.devices
                    .retain(|one| Some(one.session_id.as_str()) != id);
            }
            _ => return,
        }
        self.links.sort_by_key(|one| std::cmp::Reverse(one.created));
        self.devices
            .sort_by_key(|one| std::cmp::Reverse((one.current, one.connected, one.issued)));
        self.requests
            .sort_by(|a, b| (a.created, &a.id).cmp(&(b.created, &b.id)));
    }
}

/// What is asked of the server over HTTP.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    /// What this session may do.
    Session,
    /// Which session this is, and what it may do.
    Own,
    /// A new pairing link.
    Link {
        label: Option<String>,
        scopes: Vec<&'static str>,
    },
    /// A one-use code with which another server links this one, for agents there to do at most
    /// `access` here (`createPeerPairingCodeCommand`).
    PeerCode {
        access: String,
    },
    RevokeLink {
        id: String,
    },
    RevokeClient {
        session_id: String,
    },
    /// Every other device, and every open link.
    RevokeOthers,
    /// Lets in a device of Talia Connect that waits: the one key this link is of. It is turned away
    /// with [`Ask::RevokeLink`].
    ApproveDevice {
        link: String,
    },
    /// Ends the trust in a device of Talia Connect, and its sessions.
    RevokeTrusted {
        key: String,
    },
    /// A code that approves an agent's sign-in over MCP, at one level.
    ApprovalCode {
        access: &'static str,
    },
}

/// As upstream labels such a code; the server's list of clients shows it.
const PEER_CODE_LABEL: &str = "T3 Code link";

/// The answer to an [`Ask`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    /// The scopes of this session, and the server's sign-in policy.
    Session {
        scopes: Vec<String>,
        policy: Option<String>,
    },
    Own {
        session_id: String,
        scopes: Vec<String>,
        /// It is bound to this device's key, and whoever ends it ends all that the key opens there.
        by_key: bool,
    },
    Link(NewLink),
    /// False when there was nothing left to revoke: a link was used or over, a device gone.
    Revoked(bool),
    /// False when the device waits no longer.
    Approved(bool),
    RevokedOthers(u64),
    /// An approval code: one use, and as short-lived as a pairing link.
    Code(Secret),
    /// The code of an [`Ask::PeerCode`], and the id that ends it.
    PeerCode {
        id: String,
        code: Secret,
    },
}

/// A link just made, with its code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewLink {
    pub id: String,
    pub code: Secret,
    pub expires: Millis,
}

impl Ask {
    /// Whether it changes something: such a press is not sent without a connection.
    #[must_use]
    pub fn changes(&self) -> bool {
        !matches!(self, Self::Session | Self::Own)
    }

    /// The route it goes to.
    #[must_use]
    pub fn path(&self) -> &'static str {
        match self {
            Self::Session | Self::Own => "/api/auth/session",
            Self::Link { .. } | Self::ApprovalCode { .. } | Self::PeerCode { .. } => {
                "/api/auth/pairing-token"
            }
            Self::RevokeLink { .. } => "/api/auth/pairing-links/revoke",
            Self::RevokeClient { .. } => "/api/auth/clients/revoke",
            Self::RevokeOthers => "/api/auth/clients/revoke-others",
            Self::ApproveDevice { .. } => "/api/auth/connect-devices/approve",
            Self::RevokeTrusted { .. } => "/api/auth/connect-devices/revoke",
        }
    }

    /// The JSON that is posted; none is a `GET`.
    fn body(&self) -> Option<Value> {
        match self {
            Self::Session | Self::Own => None,
            Self::Link { label, scopes } => {
                let mut body = json!({ "scopes": scopes });
                if let Some(label) = label {
                    body["label"] = json!(label);
                }
                Some(body)
            }
            Self::PeerCode { access } => Some(json!({
                "label": PEER_CODE_LABEL,
                "access": access,
                "purpose": "peer-link",
            })),
            Self::RevokeLink { id } => Some(json!({ "id": id })),
            Self::RevokeClient { session_id } => Some(json!({ "sessionId": session_id })),
            Self::RevokeOthers => Some(json!({})),
            Self::ApproveDevice { link } => Some(json!({ "pairingLinkId": link })),
            Self::RevokeTrusted { key } => Some(json!({ "proofKeyThumbprint": key })),
            Self::ApprovalCode { access } => Some(json!({ "access": access })),
        }
    }

    /// What an answer of the server says. None when it is not what was asked for.
    #[must_use]
    pub fn read(&self, answer: &Value) -> Option<Reply> {
        Some(match self {
            Self::Own => Reply::Own {
                session_id: words(answer, "sessionId")?,
                scopes: scopes_of(answer),
                by_key: answer["sessionMethod"] == "dpop-access-token",
            },
            Self::Session => {
                if answer["authenticated"].as_bool() != Some(true) {
                    return None;
                }
                Reply::Session {
                    scopes: scopes_of(answer),
                    policy: words(&answer["auth"], "policy"),
                }
            }
            Self::Link { .. } => Reply::Link(NewLink {
                id: words(answer, "id")?,
                code: Secret::new(words(answer, "credential")?),
                expires: moment(answer, "expiresAt")?,
            }),
            Self::RevokeLink { .. } | Self::RevokeClient { .. } | Self::RevokeTrusted { .. } => {
                Reply::Revoked(answer["revoked"].as_bool()?)
            }
            Self::ApproveDevice { .. } => Reply::Approved(answer["approved"].as_bool()?),
            Self::RevokeOthers => Reply::RevokedOthers(answer["revokedCount"].as_u64()?),
            Self::ApprovalCode { .. } => Reply::Code(Secret::new(words(answer, "credential")?)),
            // A code for something else than what was asked for is not used.
            Self::PeerCode { access } => {
                if answer["purpose"] != "peer-link" || answer["access"] != access.as_str() {
                    return None;
                }
                Reply::PeerCode {
                    id: words(answer, "id")?,
                    code: Secret::new(words(answer, "credential")?),
                }
            }
        })
    }
}

/// The text of a refusal of [`Ask::PeerCode`] that the session's permissions caused.
pub const NOT_ALLOWED: &str = "not_allowed";

/// `relay:configure` that came from a press on the switch of Talia Connect is for this app alone, which
/// only the server knows (`Verified::may_give` of talia's).
const NOT_TO_GIVE: &str = "This app may not pass on \u{201c}Configure relay (admin)\u{201d}: it has it only \
    for its own switch of Talia Connect. Untick it and try again.";

/// Asks the server. Its refusal has the tag [`REFUSED`] and mostly no words; an answer that did not come has
/// the client's `NOT_REACHED` and says why.
pub(crate) async fn ask(keys: &Keys, ask: &Ask) -> Result<Reply, Refusal> {
    let refused = || Refusal {
        tag: REFUSED.to_owned(),
        text: String::new(),
    };
    let answer = http::own_answer(keys, ask.path(), ask.body()).await;
    let peer_code = matches!(ask, Ask::PeerCode { .. });
    // A link can be refused for another scope that it names too.
    let lacks_relay = matches!(ask, Ask::Link { .. }) && { answer.as_ref() }
        .is_ok_and(|(_, body)| lacks(body, RELAY_CONFIGURE));
    let answer = answer.and_then(|(status, body)| http::read_status(status, body));
    let bytes = answer.map_err(|error| match error {
        // The hand-off card says another thing when the session may not make a code.
        HttpError::Forbidden if peer_code => Refusal {
            tag: REFUSED.to_owned(),
            text: NOT_ALLOWED.to_owned(),
        },
        HttpError::Forbidden if lacks_relay => Refusal {
            tag: REFUSED.to_owned(),
            text: NOT_TO_GIVE.to_owned(),
        },
        HttpError::SignInRefused | HttpError::Forbidden | HttpError::Status(_) => refused(),
        other => Refusal {
            tag: NOT_REACHED.to_owned(),
            text: other.to_string(),
        },
    })?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| refused())?;
    ask.read(&value).ok_or_else(refused)
}

/// Whether a refusal says that it is for want of `scope`.
fn lacks(refusal: &[u8], scope: &str) -> bool {
    let refusal: Option<Value> = serde_json::from_slice(refusal).ok();
    refusal.is_some_and(|refusal| refusal["requiredPermission"] == scope)
}

/// The link that pairs another client with the server at `base`: `<base>/pair#token=<code>`.
#[must_use]
pub fn pairing_url(base: &str, code: &Secret) -> Option<Secret> {
    let mut url = Url::parse(base).ok()?;
    url.set_path("/pair");
    url.set_query(None);
    let fragment = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("token", code.reveal())
        .finish();
    url.set_fragment(Some(&fragment));
    Some(Secret::new(url.to_string()))
}

/// Whether an address names the machine that reads it: a device that scans it would call itself.
#[must_use]
pub fn loopback(base: &str) -> bool {
    let Ok(url) = Url::parse(base) else {
        return true;
    };
    let v4 = |address: Ipv4Addr| address.is_loopback() || address.is_unspecified();
    let v6 = |address: Ipv6Addr| {
        address.is_loopback()
            || address.is_unspecified()
            || address.to_ipv4_mapped().is_some_and(v4)
    };
    match url.host() {
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.');
            name == "localhost" || name.ends_with(".localhost")
        }
        Some(Host::Ipv4(address)) => v4(address),
        Some(Host::Ipv6(address)) => v6(address),
        None => true,
    }
}

/// Whether only the devices of the machine's Talia Connect account get in at an address that the server
/// lists (`accountOnly`, talia's own): it takes no pairing code there, and no other server.
#[must_use]
pub fn is_account_only(listed: &Value) -> bool {
    listed["accountOnly"] == true
}

/// The addresses a link can name, the one to show first at the front: where this app reaches the
/// server and where the server says that it listens (`directEndpoints`), the ones another device can
/// reach before those that only this machine can.
#[must_use]
pub fn addresses(origin: &str, config: &Value) -> Vec<String> {
    let direct = config["directEndpoints"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|one| !is_account_only(one))
        .filter_map(|one| one["httpBaseUrl"].as_str());
    let mut all: Vec<String> = Vec::new();
    for base in std::iter::once(origin).chain(direct) {
        let base = base.trim_end_matches('/');
        // A machine of an account is saved under an address that leads nowhere.
        let real = !base.is_empty() && !crate::connect::over_connect(base);
        if real && !all.iter().any(|one| one == base) {
            all.push(base.to_owned());
        }
    }
    all.sort_by_key(|base| loopback(base));
    all
}

/// What stands beside a link with the machine's Talia Connect address.
pub const FROM_ANYWHERE: &str = "Whoever has this link gets in once, from anywhere, until it is used \
    or expires. \u{201c}Require approval for new devices\u{201d} does not ask for it.";

/// Who can reach an address the server lists, as the web app says it (`endpointShareHint`). None
/// for one that the server does not list.
#[must_use]
pub fn audience(base: &str, config: &Value) -> Option<&'static str> {
    let listed = config["directEndpoints"].as_array()?.iter().find(|one| {
        let listed = one["httpBaseUrl"].as_str();
        listed.is_some_and(|url| url.trim_end_matches('/') == base)
    })?;
    match listed["kind"].as_str()? {
        "lan" => Some("Devices on the same network"),
        "tailnet" => Some("Devices on your private network"),
        _ => None,
    }
}

const JUST_NOW: &str = "just now";

/// `formatElapsedDurationLabel`: `just now`, `42s`, `5m`, `3h`, `2d`.
#[must_use]
pub fn elapsed(then: Millis, now: Millis) -> String {
    let seconds = (now - then) / 1000;
    match seconds {
        ..5 => JUST_NOW.to_owned(),
        5..60 => format!("{seconds}s"),
        60..3600 => format!("{}m", seconds / 60),
        3600..86_400 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86_400),
    }
}

/// `formatExpiresInLabel`.
#[must_use]
pub fn expires_in(expires: Millis, now: Millis) -> String {
    if expires <= now {
        return "Expired".to_owned();
    }
    let total = (expires - now) / 1000;
    if total < 5 {
        return "Expires in a moment".to_owned();
    }
    let (days, hours, minutes, seconds) = (
        total / 86_400,
        total % 86_400 / 3600,
        total % 3600 / 60,
        total % 60,
    );
    let parts = [(days, "d"), (hours, "h"), (minutes, "m"), (seconds, "s")];
    let said: Vec<String> = parts
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, unit)| format!("{count}{unit}"))
        .collect();
    format!("Expires in {}", said.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sign_in_that_lacks_a_standard_scope_was_made_for_less() {
        let standard: Vec<String> = standard_scopes().map(str::to_owned).collect();
        assert_eq!(standard.len(), 16);
        assert_eq!(extent(&standard), Extent::Standard);
        let mut every = standard.clone();
        every.push(RELAY_CONFIGURE.to_owned());
        assert_eq!(extent(&every), Extent::Every);
        // One of a newer server, which this app does not know, takes nothing away.
        every.push("later:read".to_owned());
        assert_eq!(extent(&every), Extent::Every);
        for at in 0..standard.len() {
            let (mut less, mut configures) = (standard.clone(), every.clone());
            less.remove(at);
            configures.remove(at);
            assert_eq!(extent(&less), Extent::Less);
            assert_eq!(extent(&configures), Extent::Less);
        }
        assert_eq!(extent(&[]), Extent::Less);
    }

    fn all() -> Vec<String> {
        SCOPES.iter().map(|one| one.scope.to_owned()).collect()
    }

    #[test]
    fn a_device_says_until_when_it_is_let_in_without_the_service() {
        let mut value = json!({"sessionId": "a", "subject": SUBJECT, "scopes": [],
            "client": {}, "issuedAt": "2026-12-23T10:00:00.000Z",
            "expiresAt": "2026-12-23T11:00:00.000Z"});
        assert_eq!(device(&value).unwrap().let_in_until, None);
        value["connectOutageUntil"] = json!("2026-12-24T10:00:00.000Z");
        let until = crate::time::millis("2026-12-24T10:00:00.000Z");
        assert_eq!(device(&value).unwrap().let_in_until, until);
    }

    #[test]
    fn a_refusal_for_another_scope_is_not_one_for_the_relay() {
        let refusal = |scope: &str| json!({"requiredPermission": scope}).to_string();
        assert!(lacks(refusal(RELAY_CONFIGURE).as_bytes(), RELAY_CONFIGURE));
        assert!(!lacks(refusal(WRITE).as_bytes(), RELAY_CONFIGURE));
        assert!(!lacks(b"<html>", RELAY_CONFIGURE));
    }

    #[test]
    fn a_code_is_not_in_debug_output() {
        let answer = json!({"id": "1", "credential": "CODEONCE2345",
            "expiresAt": "2026-12-23T10:05:00.000Z"});
        let ask = Ask::Link {
            label: None,
            scopes: vec!["orchestration:read"],
        };
        let reply = ask.read(&answer).unwrap();
        assert!(!format!("{reply:?}").contains("CODEONCE"));
        let Reply::Link(link) = reply else {
            panic!("a link")
        };
        let url = pairing_url("http://127.0.0.1:4773", &link.code).unwrap();
        assert_eq!(
            url.reveal(),
            "http://127.0.0.1:4773/pair#token=CODEONCE2345"
        );
        assert!(!format!("{url:?} {link:?}").contains("CODEONCE"));
        // The app reads its own link.
        let read = crate::pairing::Pairing::parse(url.reveal()).unwrap();
        assert_eq!(read.code, "CODEONCE2345");
    }

    #[test]
    fn the_stream_is_folded_and_ordered() {
        let device = |id: &str, current: bool, connected: bool, issued: &str| {
            json!({"sessionId": id, "subject": "one-time-token", "scopes": ["access:read"],
                "permissions": ["access:read", "access:write"], "method": "bearer-access-token",
                "client": {"deviceType": "desktop", "os": "Linux"}, "issuedAt": issued,
                "expiresAt": "2027-01-20T00:00:00.000Z", "lastConnectedAt": null,
                "connected": connected, "current": current})
        };
        let link = |id: &str, created: &str| {
            json!({"id": id, "scopes": [], "subject": "one-time-token", "createdAt": created,
                "expiresAt": "2026-12-23T10:05:00.000Z"})
        };
        let mut access = Access::default();
        access.apply(&json!({"type": "snapshot", "payload": {
            "pairingLinks": [link("a", "2026-12-23T10:00:00.000Z")],
            "clientSessions": [
                device("old", false, false, "2026-12-01T00:00:00.000Z"),
                device("me", true, true, "2026-12-02T00:00:00.000Z"),
            ], "connectDevices": []}}));
        access.apply(&json!({"type": "clientUpserted",
            "payload": device("new", false, true, "2026-12-03T00:00:00.000Z")}));
        access.apply(&json!({"type": "pairingLinkUpserted",
            "payload": link("b", "2026-12-23T10:01:00.000Z")}));
        let ids: Vec<_> = access.devices.iter().map(|one| &one.session_id).collect();
        assert_eq!(ids, ["me", "new", "old"]);
        let links: Vec<_> = access.links.iter().map(|one| &one.id).collect();
        assert_eq!(links, ["b", "a"]);
        // The name falls back to the system; all permissions count.
        assert_eq!(access.devices[0].name, "Linux");
        assert_eq!(access.devices[0].scopes.len(), 2);
        assert_eq!(access.devices[0].details, ["Desktop", "Linux"]);
        access.apply(&json!({"type": "clientRemoved", "payload": {"sessionId": "new"}}));
        access.apply(&json!({"type": "pairingLinkRemoved", "payload": {"id": "a"}}));
        assert_eq!(access.devices.len(), 2);
        assert_eq!(access.links.len(), 1);
    }

    #[test]
    fn devices_that_wait_and_that_are_trusted_are_folded() {
        let request = |id: &str, created: &str, code: &str| {
            json!({"id": id, "scopes": [], "subject": "cloud-connect", "createdAt": created,
                "expiresAt": "2026-12-23T10:10:00.000Z",
                "connectDeviceRequest": {"verificationCode": code, "client": {"os": "iOS"}}})
        };
        let trusted = |key: &str| {
            json!({"proofKeyThumbprint": key, "verificationCode": "CODE",
                "approvedAt": "2026-12-23T09:00:00.000Z"})
        };
        let mut access = Access::default();
        // A server that does not know of them says nothing of them.
        access.apply(&json!({"type": "snapshot", "payload": {
            "pairingLinks": [], "clientSessions": []}}));
        assert_eq!(access.trusted, None);
        access.apply(&json!({"type": "snapshot", "payload": {
            "pairingLinks": [request("late", "2026-12-23T10:01:00.000Z", "LATE")],
            "clientSessions": [], "connectDevices": [trusted("a")]}}));
        access.apply(&json!({"type": "pairingLinkUpserted",
            "payload": request("early", "2026-12-23T10:00:00.000Z", "EARLY")}));
        let codes: Vec<_> = access.requests.iter().map(|one| &one.code).collect();
        assert_eq!(codes, ["EARLY", "LATE"]);
        // None of them is a link that somebody could share.
        assert!(access.links.is_empty());
        assert_eq!(access.trusted.as_ref().map(Vec::len), Some(1));
        access.apply(&json!({"type": "pairingLinkRemoved", "payload": {"id": "early"}}));
        assert_eq!(access.requests.len(), 1);
        // The change of a link says nothing of the trusted ones.
        assert_eq!(access.trusted.as_ref().map(Vec::len), Some(1));

        let ask = Ask::ApproveDevice {
            link: "late".to_owned(),
        };
        assert_eq!(ask.body(), Some(json!({"pairingLinkId": "late"})));
        let read = ask.read(&json!({"approved": false}));
        assert_eq!(read, Some(Reply::Approved(false)));
        assert_eq!(ask.read(&json!({"revoked": true})), None);
        let ask = Ask::RevokeTrusted {
            key: "a".to_owned(),
        };
        assert_eq!(ask.body(), Some(json!({"proofKeyThumbprint": "a"})));
    }

    #[test]
    fn presets_and_ticks_are_the_web_app_s() {
        let allowed = all();
        let standard = Preset::Standard.scopes(&allowed);
        assert_eq!(standard.len(), 16);
        assert_eq!(Preset::of(&standard, &allowed), Some(Preset::Standard));
        let read = Preset::ReadOnly.scopes(&allowed);
        assert_eq!(Preset::of(&read, &allowed), Some(Preset::ReadOnly));
        let mut chosen = vec![];
        toggle(&mut chosen, TERMINAL_OPERATE, true);
        assert_eq!(chosen, [TERMINAL_OPERATE, TERMINAL_READ]);
        assert_eq!(Preset::of(&chosen, &allowed), None);
        toggle(&mut chosen, TERMINAL_READ, false);
        assert!(chosen.is_empty());
        // What this session lacks cannot be given.
        let few = vec!["orchestration:read".to_owned(), WRITE.to_owned()];
        assert_eq!(
            Preset::Standard.scopes(&few),
            ["orchestration:read", "access:write"]
        );
    }

    #[test]
    fn a_loopback_address_is_not_one_to_scan() {
        assert!(loopback("http://127.0.0.1:4773"));
        assert!(loopback("http://localhost:4773"));
        assert!(loopback("http://app.localhost"));
        assert!(loopback("http://[::1]:4773"));
        assert!(loopback("http://[::ffff:127.0.0.1]:4773"));
        assert!(loopback("http://0.0.0.0:4773"));
        assert!(!loopback("http://192.168.1.20:4773"));
        assert!(!loopback("https://box.tail1234.ts.net"));
        let config = json!({"directEndpoints": [
            {"kind": "lan", "httpBaseUrl": "http://192.168.1.20:4773/"},
            // A code is not taken there.
            {"kind": "lan", "httpBaseUrl": "http://192.168.7.7:4773/", "accountOnly": true},
        ]});
        assert_eq!(
            addresses("http://127.0.0.1:4773", &config),
            ["http://192.168.1.20:4773", "http://127.0.0.1:4773"]
        );
        assert_eq!(
            audience("http://192.168.1.20:4773", &config),
            Some("Devices on the same network")
        );
        assert_eq!(audience("https://box.example", &config), None);
        assert_eq!(
            addresses("https://box.example", &Value::Null),
            ["https://box.example"]
        );
        // What a machine of an account is saved under leads nowhere.
        assert_eq!(
            addresses("https://0123456789abcdef.connect.invalid/", &config),
            ["http://192.168.1.20:4773"]
        );
    }

    #[test]
    fn the_times_are_said_as_the_web_app_says_them() {
        assert_eq!(expires_in(300_000, 0), "Expires in 5m");
        assert_eq!(expires_in(299_000, 0), "Expires in 4m 59s");
        assert_eq!(expires_in(42_000, 0), "Expires in 42s");
        assert_eq!(expires_in(4_000, 0), "Expires in a moment");
        assert_eq!(expires_in(1_000, 1_000), "Expired");
        assert_eq!(expires_in(3_600_000 + 5_000, 0), "Expires in 1h 5s");
        assert_eq!(elapsed(0, 4_000), "just now");
        assert_eq!(elapsed(0, 42_000), "42s");
        assert_eq!(elapsed(0, 7_200_000), "2h");
    }
}
