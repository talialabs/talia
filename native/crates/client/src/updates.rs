//! Updating a server and the agents' programs: the requests, and what their answers mean. The
//! rules are the web app's (`versionSkew.ts`, `ServerUpdateAction.tsx`, `state/server.ts`,
//! `ProviderUpdateLaunchNotification.logic.ts`, `providerStatus.ts`); what they answer is recorded
//! from upstream's own code in `tests/upstream/updates.mjs`.

pub mod install;
pub mod kept;

use std::cmp::Ordering;
use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::client::NOT_REACHED;
use crate::limits::driver_name;
use crate::refusals;
use crate::rpc::{INTERRUPTED, Refusal};
use crate::time::Millis;

/// The version this app is built against, as the web app's `APP_VERSION`: a server that says an
/// older one is behind. Kept in step with the server's by a test below.
pub const APP_VERSION: &str = "0.1.17";

pub const UPDATE_SERVER: &str = "server.updateServer";
pub const UPDATE_SERVER_PROGRESS: &str = "server.updateServerWithProgress";
pub const COMMIT_DESKTOP: &str = "server.commitDesktopUpdate";
pub const UPDATE_PROVIDER: &str = "server.updateProvider";
/// Says when a server is up again, and how an update of it went.
pub const LIFECYCLE: &str = "subscribeServerLifecycle";

// ---- Versions ----

#[derive(Debug)]
struct Semver {
    numbers: [u64; 3],
    pre: Vec<String>,
}

fn parse(version: &str) -> Option<Semver> {
    let version = version.trim().split('+').next().unwrap_or_default();
    let (main, pre) = match version.split_once('-') {
        Some((main, pre)) => (main, pre),
        None => (version, ""),
    };
    let mut parts: Vec<&str> = main.split('.').map(str::trim).collect();
    if parts.iter().any(|part| part.is_empty()) {
        return None;
    }
    while parts.len() < 3 {
        parts.push("0");
    }
    let [major, minor, patch] = parts[..] else {
        return None;
    };
    let number = |part: &str| {
        let digits = !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
        digits.then(|| part.parse::<u64>().ok()).flatten()
    };
    Some(Semver {
        numbers: [
            number(major.strip_prefix('v').unwrap_or(major))?,
            number(minor)?,
            number(patch)?,
        ],
        pre: { pre.split('.').map(str::trim) }
            .filter(|part| !part.is_empty())
            .map(str::to_owned)
            .collect(),
    })
}

fn identifier(left: &str, right: &str) -> Ordering {
    let numeric = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    match (numeric(left), numeric(right)) {
        (true, true) => {
            let trimmed = |part: &str| part.trim_start_matches('0').to_owned();
            let (left, right) = (trimmed(left), trimmed(right));
            left.len().cmp(&right.len()).then_with(|| left.cmp(&right))
        }
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (false, false) => left.cmp(right),
    }
}

fn compare(left: &str, right: &str) -> Ordering {
    let (Some(a), Some(b)) = (parse(left), parse(right)) else {
        return left.cmp(right);
    };
    a.numbers
        .cmp(&b.numbers)
        .then_with(|| match (a.pre.is_empty(), b.pre.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => { a.pre.iter().zip(&b.pre) }
                .map(|(a, b)| identifier(a, b))
                .find(|order| order.is_ne())
                .unwrap_or_else(|| a.pre.len().cmp(&b.pre.len())),
        })
}

/// The server's version and this app's, when the server is behind (`resolveVersionMismatch`).
#[must_use]
pub fn behind(server: &str, app: &str) -> Option<(String, String)> {
    let (server, app) = (server.trim(), app.trim());
    if server.is_empty() || app.is_empty() {
        return None;
    }
    let core = |version: &str| {
        version
            .split(['-', '+'])
            .next()
            .unwrap_or_default()
            .to_owned()
    };
    let nightly = |version: &str| {
        parse(version).is_some_and(|one| one.pre.first().is_some_and(|pre| pre == "nightly"))
    };
    let full = nightly(app) && nightly(server);
    let older = if parse(&core(app)).is_some() && parse(&core(server)).is_some() {
        let order = if full {
            compare(server, app)
        } else {
            compare(&core(server), &core(app))
        };
        order.is_lt()
    } else {
        server != app
    };
    older.then(|| (server.to_owned(), app.to_owned()))
}

/// `nightly`, `preview` or `stable` (`cliReleaseChannelOf`).
fn channel(version: &str) -> &'static str {
    let digits = |part: &str, length: Option<usize>| {
        !part.is_empty()
            && length.is_none_or(|length| part.len() == length)
            && part.bytes().all(|byte| byte.is_ascii_digit())
    };
    let Some((head, tail)) = version.split_once('-') else {
        return "stable";
    };
    if head.is_empty() || head.contains('+') {
        return "stable";
    }
    for name in ["nightly", "preview"] {
        let rest = tail
            .strip_prefix(name)
            .and_then(|rest| rest.strip_prefix('.'));
        if let Some((date, number)) = rest.and_then(|rest| rest.split_once('.'))
            && digits(date, Some(8))
            && digits(number, None)
        {
            return name;
        }
    }
    "stable"
}

/// Whether an update from `from` to `to` goes between Stable and Nightly.
#[must_use]
pub fn crosses_track(from: &str, to: &str) -> bool {
    let (from, to) = (channel(from), channel(to));
    from != to && from != "preview" && to != "preview"
}

/// The command to run on the server's machine (`manualServerUpdateCommand`).
#[must_use]
pub fn manual_command(target: &str, installation: &Value) -> String {
    let quote = |key: &str| {
        let value = installation[key].as_str().unwrap_or_default();
        format!("'{}'", value.replace('\'', "'\\''"))
    };
    match installation["kind"].as_str() {
        Some("npm-global") => {
            format!(
                "npm install --global --prefix {} t3@{target}",
                quote("prefix")
            )
        }
        Some("t3-launcher") => format!(
            "{} update --base-dir {} {target}",
            quote("launcher"),
            quote("baseDir")
        ),
        Some("pnpm-dlx") => format!("pnpm dlx t3@{target}"),
        Some("bunx") => format!("bunx t3@{target}"),
        _ => format!("npx t3@{target}"),
    }
}

/// Whether the command updates what is installed, and not only starts the newer one once.
#[must_use]
pub fn updates_install(installation: &Value) -> bool {
    matches!(
        installation["kind"].as_str(),
        Some("npm-global" | "t3-launcher")
    )
}

// ---- The server ----

/// How a server updates itself (`serverSelfUpdate`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    BootService,
    Respawn,
    /// The desktop app that runs it updates itself, and takes the server along.
    Desktop,
    /// It cannot, but this app has started it over SSH and has its machine do it.
    Ssh,
}

/// What can be done about an old server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Way {
    /// It updates itself when asked. `progress`: it says how far it is.
    Run { method: Method, progress: bool },
    /// It cannot: the command to run on its machine.
    Copy { command: String, install: bool },
    /// Nothing to press; why.
    Note(String),
}

/// A server that is behind, and what to do about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub from: String,
    pub to: String,
    pub way: Way,
    /// The organization allows no updates: said in place of the button.
    pub denial: Option<String>,
    /// Threads that run go on after the restart.
    pub continues: bool,
    /// `to` is a release of talia, and not the version that its server says it is.
    pub talia: bool,
}

/// Puts into an event with the server's environment what the server says of its installation
/// elsewhere (`/.well-known/t3/environment`): a talia from before `with_installation` (talia-config)
/// leaves it out of its configuration and of `ready`.
pub(crate) fn complete(event: &mut Value, installation: &Value) {
    for place in ["/config", "/payload"] {
        let place = format!("{place}/environment/capabilities");
        if let Some(Value::Object(all)) = event.pointer_mut(&place) {
            all.entry("serverInstallation")
                .or_insert_with(|| installation.clone());
        }
    }
}

/// The command for a server that cannot update itself. Only for an install of upstream's that is
/// known: any other server (talia, or a kind of a later version) would get `npx t3`, which puts
/// another program beside it.
fn by_hand(target: &str, installation: &Value) -> Way {
    match installation["kind"].as_str() {
        Some("npx" | "pnpm-dlx" | "bunx" | "npm-global" | "t3-launcher") => Way::Copy {
            command: manual_command(target, installation),
            install: updates_install(installation),
        },
        _ => Way::Note("Update the server on its machine.".to_owned()),
    }
}

/// `talia update` by its whole path: a server that came with an app or before the command `talia`
/// was made has none that a shell finds.
pub const UPDATE_COMMAND: &str = "~/.local/share/talia-app/talia update";

/// How a server is updated that speaks an older version of the protocol than this app, and so
/// cannot be asked (`OutdatedServerUpdateAction`, which asks it all the same in the old one).
/// `environment`: what it said of itself when it was last heard, or nothing. The rest is as in
/// [`offer_to`].
#[must_use]
pub fn unasked(environment: &Value, app: &str, goal: Option<&str>, ours: bool) -> Way {
    let installation = &environment["capabilities"]["serverInstallation"];
    let version = environment["serverVersion"].as_str().unwrap_or_default();
    if !version.is_empty() && installation["kind"] != "talia" && waits(version).is_none() {
        return by_hand(app, installation);
    }
    let release = installation["release"].as_str();
    // Its own channel may have nothing that speaks this app's version yet.
    let other = goal
        .map(channel)
        .filter(|to| release.is_some_and(|release| channel(release) != *to));
    match other {
        None if ours && goal.is_some() => Way::Run {
            method: Method::Ssh,
            progress: false,
        },
        None => Way::Copy {
            command: UPDATE_COMMAND.to_owned(),
            install: true,
        },
        Some(other) => Way::Copy {
            command: format!("{UPDATE_COMMAND} --channel {other}"),
            install: true,
        },
    }
}

/// The newer version of talia that waits, by what the server says in place of its version
/// meanwhile: `talia 0.4.0 (0.5.0 is ready)`.
fn waits(said: &str) -> Option<&str> {
    let (_, newer) = said.strip_prefix("talia ")?.split_once(" (")?;
    newer.strip_suffix(" is ready)")
}

/// What the server says it is, for a person: `talia 0.4.0` where it says its release.
#[must_use]
pub fn said(environment: &Value) -> Option<String> {
    let version = environment["serverVersion"].as_str()?.trim();
    let installation = &environment["capabilities"]["serverInstallation"];
    match installation["release"].as_str() {
        Some(release) if installation["kind"] == "talia" && waits(version).is_none() => {
            Some(format!("talia {release}"))
        }
        _ => Some(version.to_owned()),
    }
}

/// What is said of a server of talia from before servers said which release they are.
const OLDER: &str = "An older talia runs there. As the background service it fetches the new \
                     version by itself, within about an hour, and then it can be updated here. \
                     `talia update` on that machine does it at once.";

/// What a talia that cannot be replaced from outside says when it was not started as the service,
/// before the rest of its sentence. Never changed: those servers go on saying it.
const BY_HAND: &str = "talia was started by hand there, not as its background service.";

/// A server of talia that is older than `goal`, the release this app is of or goes to: its
/// `serverVersion` is the same through many releases of talia. None: it is as new, or what waits
/// there says more ([`waits`]).
///
/// `ours`: this app has started it over SSH and is connected to its machine.
fn behind_talia(environment: &Value, goal: &str, ours: bool) -> Option<(String, Way)> {
    let installation = &environment["capabilities"]["serverInstallation"];
    if installation["kind"] != "talia" {
        return None;
    }
    let is_older = |release: &str| compare(release, goal).is_lt();
    let waiting = waits(environment["serverVersion"].as_str()?);
    let release = installation["release"].as_str();
    if !waiting.is_none_or(is_older) || !release.is_none_or(is_older) {
        return None;
    }
    let why = installation["cannotUpdate"].as_str();
    // One from before that sentence says nothing at all.
    let by_hand = match why {
        Some(why) => why.starts_with(BY_HAND),
        None => installation["updatesTo"].is_null() && waiting.is_none(),
    };
    let ours = ours && by_hand;
    let way = if let Some(why) = why.filter(|_| !ours) {
        Way::Note(why.to_owned())
    } else if release.is_some_and(|release| channel(release) != channel(goal)) {
        Way::Note(format!(
            "It follows another channel. `talia update --channel {}` on that machine brings it to \
             this app's.",
            channel(goal)
        ))
    } else if ours {
        // Of one that does not say its release, its machine looks at the channel.
        Way::Run {
            method: Method::Ssh,
            progress: false,
        }
    } else if installation["updatesTo"] == "newest" {
        Way::Run {
            method: Method::BootService,
            progress: true,
        }
    } else if waiting.is_some() {
        return None;
    } else {
        Way::Note(OLDER.to_owned())
    };
    Some((said(environment)?, way))
}

/// What the configuration says about an old server, for an app of version `app`. `goal`: the
/// release of talia that this app is, or goes to by the same press. A build from source has none.
#[must_use]
pub fn offer(config: &Value, app: &str, goal: Option<&str>) -> Option<Offer> {
    offer_to(config, app, goal, false)
}

/// [`offer`]. `ours`: this app has started the server over SSH and is connected to its machine.
#[must_use]
pub fn offer_to(config: &Value, app: &str, goal: Option<&str>, ours: bool) -> Option<Offer> {
    let environment = &config["environment"];
    let capabilities = &environment["capabilities"];
    if let Some(goal) = goal
        && let Some((from, way)) = behind_talia(environment, goal, ours)
    {
        let runs = matches!(way, Way::Run { .. });
        return Some(Offer {
            to: goal.to_owned(),
            from,
            way,
            denial: denial(config),
            continues: runs && continues(config),
            talia: true,
        });
    }
    let (from, to) = behind(environment["serverVersion"].as_str()?, app)?;
    let waits = waits(&from).map(str::to_owned);
    let method = match capabilities["serverSelfUpdate"].as_str() {
        Some("boot-service") => Some(Method::BootService),
        Some("respawn") => Some(Method::Respawn),
        Some("desktop-managed") => Some(Method::Desktop),
        _ => None,
    };
    let way = match method {
        Some(Method::Desktop) if capabilities["desktopAppUpdate"] != true => {
            let why = "Update the desktop app on that machine to update this server.";
            Way::Note(why.to_owned())
        }
        Some(_) if waits.is_none() && crosses_track(&from, &to) => {
            let why =
                "Switching between Stable and Nightly is done in the web app or on that machine.";
            Way::Note(why.to_owned())
        }
        Some(method) => Way::Run {
            method,
            progress: capabilities["serverSelfUpdateProgress"] == true,
        },
        None => by_hand(&to, &capabilities["serverInstallation"]),
    };
    let goes_on = capabilities["serverUpdateThreadContinuation"] == true;
    Some(Offer {
        talia: waits.is_some(),
        to: waits.unwrap_or(to),
        from,
        way,
        denial: denial(config),
        continues: goes_on && continues(config),
    })
}

/// The server runs what a press of an app of version `app` with this `goal` would bring it to, or
/// something newer. False also of a server that has not said yet what it is.
#[must_use]
pub fn reached(config: &Value, app: &str, goal: Option<&str>) -> bool {
    let version = config["environment"]["serverVersion"].as_str();
    version.is_some_and(|version| !version.is_empty()) && offer(config, app, goal).is_none()
}

fn denial(config: &Value) -> Option<String> {
    let policy = &config["managedPolicy"];
    (policy["limits"]["updates"]["mode"] == "off").then(|| {
        let organization = policy["organization"].as_str().unwrap_or_default();
        format!("{organization} manages talia updates.")
    })
}

/// Whether threads that a restart interrupts go on by themselves: the setting of the server.
#[must_use]
pub fn continues(config: &Value) -> bool {
    config["settings"]["continueThreadsAfterServerUpdate"] != false
}

/// Whether the session may update the server (`environment:maintain`, `sessionGrantsScope`).
#[must_use]
pub fn may_maintain(session: &Value) -> bool {
    const SCOPE: &str = "environment:maintain";
    let holds = |key: &str, scope: &str| {
        { session[key].as_array() }.is_some_and(|all| all.iter().any(|one| one == scope))
    };
    if session["authenticated"] != true {
        return false;
    }
    if session["permissions"].is_array() {
        return holds("permissions", SCOPE);
    }
    holds("scopes", SCOPE)
        || (session["auth"]["serverUpdateScope"].is_null()
            && holds("scopes", "orchestration:operate"))
}

/// How far an update of a server is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Downloading,
    Installing,
    Resuming,
}

impl Stage {
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Downloading | Self::Installing => "Downloading…",
            Self::Resuming => "Restarting…",
        }
    }
}

/// What the server answers once it has taken an update on (`ServerSelfUpdateResult`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Accepted {
    pub target: String,
    pub desktop: bool,
    pub update_id: Option<String>,
    /// To be given back, so that the desktop app installs what it prepared.
    pub token: Option<String>,
    /// The connection broke before the answer, so whether the server took it on is not known.
    pub unheard: bool,
    /// Somebody else began it, so its id is not known.
    pub joined: Option<Joined>,
}

/// It ends with this version or a newer one, or when the server comes back without it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Joined {
    pub to: String,
    /// `to` is a release of talia.
    pub talia: bool,
}

impl Accepted {
    #[must_use]
    pub fn read(result: &Value) -> Option<Self> {
        let text = |key: &str| result[key].as_str().map(str::to_owned);
        Some(Self {
            target: text("targetVersion")?,
            desktop: result["method"] == "desktop-app",
            update_id: text("updateId"),
            token: text("desktopUpdateToken"),
            unheard: false,
            joined: None,
        })
    }

    /// What stands for an answer that was lost. `progress` is the last event before that, or
    /// null: talia says in each which update it is and what version it will say, which can be
    /// another one than `asked`. While it still fetches that version it knows only the first, and
    /// the word on that update is enough.
    #[must_use]
    pub fn unheard(asked: &str, progress: &Value) -> Self {
        let text = |key: &str| progress[key].as_str().map(str::to_owned);
        Self {
            target: text("targetVersion").unwrap_or_else(|| match text("updateId") {
                Some(_) => String::new(),
                None => asked.to_owned(),
            }),
            desktop: false,
            update_id: text("updateId"),
            token: None,
            unheard: true,
            joined: None,
        }
    }

    /// An update to `to`, or to a newer version, that the server was at already when it was asked.
    #[must_use]
    pub fn joined(to: &str, talia: bool) -> Self {
        Self {
            target: String::new(),
            desktop: false,
            update_id: None,
            token: None,
            unheard: true,
            joined: Some(Joined {
                to: to.to_owned(),
                talia,
            }),
        }
    }
}

/// An update that a server has taken on, as it is written down while this app restarts: the next
/// start follows it to its end (`followHandedOffServers`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Handed {
    /// What the server will say it is.
    pub target: String,
    pub update_id: Option<String>,
    /// The version, for the person.
    pub to: String,
    pub talia: bool,
    /// Until when it is waited for.
    pub until: Millis,
    /// This app had its machine do it over SSH, which can be asked how it is ([`Method::Ssh`]).
    #[serde(default)]
    pub ssh: bool,
}

/// A `ready` of the lifecycle stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ready {
    pub version: String,
    /// The release of a talia that says it.
    pub release: Option<String>,
    pub at: String,
    outcome: Option<Outcome>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Outcome {
    id: String,
    status: String,
    target: String,
    reason: Option<String>,
}

impl Ready {
    #[must_use]
    pub fn read(event: &Value) -> Option<Self> {
        if event["type"] != "ready" {
            return None;
        }
        let payload = &event["payload"];
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let outcome = &payload["updateOutcome"];
        Some(Self {
            version: text(&payload["environment"]["serverVersion"]),
            release: payload["environment"]["capabilities"]["serverInstallation"]["release"]
                .as_str()
                .map(str::to_owned),
            at: text(&payload["at"]),
            outcome: outcome["id"].as_str().map(|id| Outcome {
                id: id.to_owned(),
                status: text(&outcome["status"]),
                target: text(&outcome["targetVersion"]),
                reason: outcome["reason"].as_str().map(str::to_owned),
            }),
        })
    }

    /// Whether this is the server the update was to bring, or the end of the wait for it
    /// (`matchesServerUpdateResumeEvent`). `accepted_at`: when the process that took the update
    /// on said it was ready. After a lost answer another process alone ends nothing: only the word
    /// on this very update does.
    #[must_use]
    pub fn ends(&self, accepted: &Accepted, accepted_at: Option<&str>) -> bool {
        if let Some(joined) = &accepted.joined {
            return self.is_at(joined) || accepted_at.is_some_and(|at| at != self.at);
        }
        if accepted.desktop && accepted.token.is_some() {
            return true;
        }
        match &accepted.update_id {
            None => self.version == accepted.target,
            Some(id) => {
                self.outcome.as_ref().is_some_and(|one| one.id == *id)
                    || (!accepted.unheard && accepted_at.is_some_and(|at| at != self.at))
            }
        }
    }

    /// It is that version or newer. A talia from before `release` is not: what it says instead
    /// ("0.1.17") is no release of talia.
    fn is_at(&self, joined: &Joined) -> bool {
        let version = (!joined.talia).then_some(self.version.as_str());
        let runs = self.release.as_deref().or(version);
        runs.is_some_and(|runs| compare(runs, &joined.to).is_ge())
    }

    /// # Errors
    /// The sentence why the server is not on the new version
    /// (`validateServerUpdateReadyEvent`).
    pub fn check(&self, accepted: &Accepted) -> Result<(), String> {
        if let Some(joined) = &accepted.joined
            && !self.is_at(joined)
        {
            let to = &joined.to;
            let reason = { self.outcome.as_ref() }.and_then(|one| one.reason.clone());
            return Err(reason.unwrap_or_else(|| format!("The server came back without {to}.")));
        }
        let Some(id) = &accepted.update_id else {
            return Ok(());
        };
        let outcome = self.outcome.as_ref().filter(|one| one.id == *id);
        let is_it =
            |version: &str| accepted.target.is_empty() || version == accepted.target.as_str();
        let committed = outcome.is_some_and(|one| one.status == "committed" && is_it(&one.target));
        if committed && is_it(&self.version) {
            return Ok(());
        }
        Err(outcome
            .and_then(|one| one.reason.clone())
            .unwrap_or_else(|| {
                "The service launcher resumed without committing the requested server version."
                    .to_owned()
            }))
    }
}

#[must_use]
pub fn server_payload(target: &str) -> Value {
    json!({ "targetVersion": target })
}

#[must_use]
pub fn commit_payload(token: &str) -> Value {
    json!({ "requestId": token })
}

/// The connection broke after the request was sent: the server may have taken it.
#[must_use]
pub fn lost(refusal: &Refusal) -> bool {
    refusal.tag == NOT_REACHED && !refusal.never_sent()
}

/// The server ended the request without an answer or an error, as one that stops does.
#[must_use]
pub fn interrupted(refusal: &Refusal) -> bool {
    refusal.tag.is_empty() && refusal.text == INTERRUPTED
}

/// The connection holds and the server has not answered within the time the client waits.
#[must_use]
pub fn timed_out(refusal: &Refusal) -> bool {
    refusal.tag == NOT_REACHED && refusal.text == TIMED_OUT
}

const TIMED_OUT: &str = "The server did not confirm it in time.";

/// What is said of an installer whose end was not heard.
pub const MAY_STILL_RUN: &str = "Connection lost; the update may still be running.";

/// The server is at an update already, which somebody else asked for or this app before it was
/// closed. The words are the server's, upstream's and talia's.
#[must_use]
pub fn is_at_one(refusal: &Refusal) -> bool {
    words(refusal).contains("A server update is already in progress")
}

/// What a refusal says, as the message of upstream's error class.
#[must_use]
pub fn words(refusal: &Refusal) -> String {
    refusals::said(refusal)
}

// ---- The agents' programs ----

fn text(value: &Value, key: &str) -> Option<String> {
    value[key].as_str().map(str::to_owned)
}

/// `v1.2.3`, or an Antigravity build's date (`getProviderVersionLabel`).
#[must_use]
pub fn version_label(version: &str) -> String {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    if let Some(rest) = version.strip_prefix("agy_acp_server_") {
        let mut parts = rest.splitn(3, '_');
        let (date, build) = (
            parts.next().unwrap_or_default(),
            parts.next().unwrap_or_default(),
        );
        let candidate = parts.next();
        let word = |part: &str| {
            !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        };
        if date.len() == 8 && digits(date) && digits(build) && candidate.is_none_or(word) {
            let day = format!("{}-{}-{}", &date[..4], &date[4..6], &date[6..]);
            return match candidate {
                Some(candidate) => format!("{day} {candidate}"),
                None => day,
            };
        }
    }
    if version.starts_with(|c: char| c.is_ascii_digit()) {
        format!("v{version}")
    } else {
        version.to_owned()
    }
}

fn latest_incompatible(provider: &Value) -> bool {
    matches!(
        provider["compatibilityAdvisory"]["latestVersionStatus"].as_str(),
        Some("broken" | "unsupported")
    )
}

/// What the card says about the version of a provider's program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Advisory {
    pub title: String,
    pub detail: String,
    /// The command to run by hand.
    pub command: Option<String>,
    /// The version the button installs, when it is not the newest.
    pub target: Option<String>,
    /// Said in the colour of a warning.
    pub strong: bool,
    /// The version that is there does not work as it should, and not only that there is a newer.
    pub warns: bool,
    /// Its package is missing: it has to be installed again.
    pub reinstall: bool,
}

/// `getProviderVersionAdvisoryPresentation`, else the reinstall.
#[must_use]
pub fn advisory(provider: &Value) -> Option<Advisory> {
    let enabled = provider["enabled"] == json!(true);
    let advisory = &provider["versionAdvisory"];
    let compatibility = &provider["compatibilityAdvisory"];
    presented(advisory, compatibility, enabled).or_else(|| {
        let command = reinstall_command(provider).filter(|_| enabled)?;
        Some(Advisory {
            title: "Reinstall needed".to_owned(),
            detail: "This installation is missing files it needs to start. Reinstall it to fix it."
                .to_owned(),
            command: Some(command),
            target: None,
            strong: true,
            warns: true,
            reinstall: true,
        })
    })
}

fn presented(advisory: &Value, compatibility: &Value, shown: bool) -> Option<Advisory> {
    // Also for a provider that is off.
    let incompatible = matches!(
        compatibility["latestVersionStatus"].as_str(),
        Some("broken" | "unsupported")
    );
    let title = match compatibility["status"].as_str() {
        Some("graceful") => Some("Limited support"),
        Some("unsupported") => Some("Unsupported version"),
        Some("broken") => Some("Known broken version"),
        _ => None,
    };
    let current = advisory["status"] == "current";
    if let Some(title) = title.filter(|_| shown) {
        let target = text(compatibility, "recommendedVersion");
        let recommendation = { target.as_deref().map(version_label) }
            .or_else(|| text(compatibility, "recommendedRange"));
        let detail = text(compatibility, "message").unwrap_or_else(|| match recommendation {
            Some(version) => format!("Use {version} for full support."),
            None => "Update for full support.".to_owned(),
        });
        let command = (target.is_none() && !incompatible && !current)
            .then(|| text(advisory, "updateCommand"))
            .flatten();
        return Some(Advisory {
            title: title.to_owned(),
            detail,
            command,
            target,
            strong: compatibility["status"] != "graceful",
            warns: true,
            reinstall: false,
        });
    }
    let status = advisory["status"].as_str()?;
    if status == "current" || status == "unknown" || incompatible {
        return None;
    }
    let detail =
        text(advisory, "message").unwrap_or_else(|| match advisory["latestVersion"].as_str() {
            Some(version) => {
                format!("Update available: install {}.", version_label(version))
            }
            None => "Update available: install the latest provider version.".to_owned(),
        });
    Some(Advisory {
        title: "Update available".to_owned(),
        detail,
        command: text(advisory, "updateCommand"),
        target: None,
        strong: false,
        warns: false,
        reinstall: false,
    })
}

/// `getProviderReinstallCommand`.
#[must_use]
pub fn reinstall_command(provider: &Value) -> Option<String> {
    let advisory = &provider["versionAdvisory"];
    let missing = provider["installed"] == json!(true)
        && provider["status"] == "error"
        && provider["version"].as_str().is_none_or(str::is_empty)
        && { provider["message"].as_str() }
            .is_some_and(|message| message.contains("Missing optional dependency"));
    (missing && !latest_incompatible(provider) && advisory["canUpdate"] == json!(true))
        .then(|| text(advisory, "updateCommand"))
        .flatten()
        .filter(|command| !command.is_empty())
}

fn behind_latest(provider: &Value) -> bool {
    provider["enabled"] == json!(true)
        && !latest_incompatible(provider)
        && provider["versionAdvisory"]["status"] == "behind_latest"
}

/// What the card's button does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Offered {
    /// To the newest version; `reinstall` when the program is there only in part.
    Update { reinstall: bool },
    /// To the version that is recommended.
    Install(String),
}

/// The card's button, if it has one (`onRunVersionAction`).
#[must_use]
pub fn offered(provider: &Value) -> Option<Offered> {
    let shown = advisory(provider)?;
    if let Some(target) = shown.target {
        let compatibility = &provider["compatibilityAdvisory"];
        let can = { compatibility["message"].as_str() }.is_some_and(|words| !words.is_empty())
            && provider["versionAdvisory"]["canInstallVersion"] == json!(true);
        return can.then_some(Offered::Install(target));
    }
    let candidate =
        behind_latest(provider) && provider["versionAdvisory"]["canUpdate"] == json!(true);
    (candidate || reinstall_command(provider).is_some()).then_some(Offered::Update {
        reinstall: shown.reinstall,
    })
}

#[must_use]
pub fn provider_payload(driver: &str, instance: &str, target: Option<&str>) -> Value {
    let mut payload = json!({ "provider": driver, "instanceId": instance });
    if let Some(target) = target {
        payload["targetVersion"] = json!(target);
    }
    payload
}

#[must_use]
pub fn active(provider: &Value) -> bool {
    matches!(
        provider["updateState"]["status"].as_str(),
        Some("queued" | "running")
    )
}

/// The line that says how far it is, while it runs.
#[must_use]
pub fn progress(provider: &Value) -> Option<String> {
    active(provider)
        .then(|| text(&provider["updateState"], "message"))
        .flatten()
}

/// Why the last update did not do what it was to.
#[must_use]
pub fn problem(provider: &Value) -> Option<String> {
    matches!(
        provider["updateState"]["status"].as_str(),
        Some("failed" | "unchanged")
    )
    .then(|| text(&provider["updateState"], "message"))
    .flatten()
}

/// What the program printed while it was to be updated, as it can be shown.
#[must_use]
pub fn output(provider: &Value) -> Option<String> {
    problem(provider)?;
    let shown = readable(&text(&provider["updateState"], "output")?);
    (!shown.is_empty()).then_some(shown)
}

/// How many lines and characters of it are shown, and how many of them from its start: the server
/// puts what went to stderr first.
const OUTPUT_LINES: (usize, usize) = (12, 8);
const OUTPUT_CHARS: (usize, usize) = (2000, 1500);

/// Terminal output as plain text: without escape sequences and control characters, a line that a
/// progress bar wrote over as it ended up, and the middle left out of what is long.
fn readable(printed: &str) -> String {
    let mut plain = String::new();
    let mut chars = printed.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                // A control sequence ends with a letter or a sign, a string command with BEL or ST.
                Some('[') => {
                    chars.find(|c| ('@'..='~').contains(c));
                }
                Some(']') => {
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' || (c == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\n' | '\r' | '\t' => plain.push(c),
            c if c.is_control() => {}
            c => plain.push(c),
        }
    }
    let lines: Vec<&str> = { plain.lines() }
        .map(|line| {
            let written = line.rsplit('\r').find(|part| !part.is_empty());
            written.unwrap_or_default().trim_end()
        })
        .collect();
    let mut all = lines.join("\n").trim_matches('\n').to_owned();
    let lines: Vec<&str> = all.lines().collect();
    let (most, head) = OUTPUT_LINES;
    if lines.len() > most {
        let tail = &lines[lines.len() - (most - head)..];
        all = format!("{}\n…\n{}", lines[..head].join("\n"), tail.join("\n"));
    }
    let length = all.chars().count();
    let (most, head) = OUTPUT_CHARS;
    if length > most {
        let start: String = all.chars().take(head).collect();
        let end: String = all.chars().skip(length - (most - head)).collect();
        all = format!("{start}\n…\n{end}");
    }
    all
}

/// An update that is installed but not yet the running one (`getProviderRestartNotice`).
#[must_use]
pub fn restart_notice(provider: &Value) -> Option<String> {
    let installed = provider["installedVersion"].as_str()?;
    let version = provider["version"].as_str()?;
    (provider["updateState"]["status"] == "succeeded" && installed != version)
        .then(|| text(&provider["updateState"], "message"))
        .flatten()
}

fn all(providers: &Value) -> impl Iterator<Item = &Value> {
    providers.as_array().into_iter().flatten()
}

fn driver_of(provider: &Value) -> &str {
    provider["driver"].as_str().unwrap_or_default()
}

/// One for each driver: the default instance, else the one looked at last
/// (`dedupeProvidersByDriver`).
fn by_driver<'a>(providers: impl Iterator<Item = &'a Value>) -> Vec<&'a Value> {
    let mut kept: Vec<&Value> = Vec::new();
    for provider in providers {
        let driver = driver_of(provider);
        let Some(current) = kept.iter_mut().find(|one| driver_of(one) == driver) else {
            kept.push(provider);
            continue;
        };
        let default = |one: &Value| one["instanceId"].as_str() == Some(driver);
        let newer = provider["checkedAt"].as_str() >= current["checkedAt"].as_str();
        if default(provider) || (!default(current) && newer) {
            *current = provider;
        }
    }
    kept
}

/// The programs that one press can update (`collectProviderUpdateCandidates`,
/// `canOneClickUpdateProviderCandidate`).
#[must_use]
pub fn one_click(providers: &Value) -> Vec<&Value> {
    let candidate =
        |one: &&Value| behind_latest(one) && one["versionAdvisory"]["latestVersion"].is_string();
    by_driver(all(providers).filter(candidate))
        .into_iter()
        .filter(|one| {
            if active(one) || one["versionAdvisory"]["canUpdate"] != json!(true) {
                return false;
            }
            let mut commands = HashSet::new();
            for other in all(providers).filter(|other| driver_of(other) == driver_of(one)) {
                if !candidate(&other) {
                    continue;
                }
                if other["versionAdvisory"]["canUpdate"] != json!(true) {
                    return false;
                }
                commands.insert(other["versionAdvisory"]["updateCommand"].as_str());
            }
            commands.len() == 1
        })
        .collect()
}

/// The programs that are behind, whether a press can update them or not.
#[must_use]
pub fn outdated(providers: &Value) -> Vec<&Value> {
    by_driver(
        all(providers).filter(|one| {
            behind_latest(one) && one["versionAdvisory"]["latestVersion"].is_string()
        }),
    )
}

/// How the pill at the sidebar's bottom looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Loading,
    Warning,
    Error,
    Success,
}

/// The pill that says what became of the updates of the programs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pill {
    pub tone: Tone,
    pub title: String,
    pub description: String,
    /// What closing it puts away; none while it runs.
    pub keys: Vec<String>,
    /// It goes by itself.
    pub passes: bool,
}

/// "A", "A and B", "A, B, and C".
#[must_use]
pub fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [one, two] => format!("{one} and {two}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    }
}

fn names(providers: &[&Value]) -> String {
    let all: Vec<String> = { providers.iter() }
        .map(|one| driver_name(driver_of(one)).to_owned())
        .collect();
    listed(&all)
}

fn finished(provider: &Value) -> &str {
    provider["updateState"]["finishedAt"]
        .as_str()
        .unwrap_or_default()
}

fn terminal_key(provider: &Value) -> String {
    let state = &provider["updateState"];
    format!(
        "{}:{}:{}:{}",
        state["status"].as_str().unwrap_or_default(),
        driver_of(provider),
        state["finishedAt"].as_str().unwrap_or("pending"),
        state["message"].as_str().unwrap_or_default()
    )
}

const NEW_SESSIONS: &str = "New sessions will use the updated provider.";
const NEW_SESSIONS_MANY: &str = "New sessions will use the updated providers.";

/// `getProviderUpdateSidebarPillView`. `after`: what finished before this is not told.
#[must_use]
pub fn pill(providers: &Value, after: &str, dismissed: &HashSet<String>) -> Option<Pill> {
    let running = by_driver(all(providers).filter(|one| active(one)));
    if let Some(first) = running.first() {
        let listed = names(&running);
        let one = running.len() == 1;
        return Some(Pill {
            tone: Tone::Loading,
            title: if one {
                format!("Updating {}", driver_name(driver_of(first)))
            } else {
                format!("Updating {} providers", running.len())
            },
            description: if one {
                format!("{listed} update in progress.")
            } else {
                format!("{listed} updates are in progress.")
            },
            keys: Vec::new(),
            passes: false,
        });
    }
    // The newest of each driver, so that an older result of the default does not hide it.
    let mut newest: Vec<&Value> = Vec::new();
    for provider in all(providers).filter(|one| {
        matches!(
            one["updateState"]["status"].as_str(),
            Some("failed" | "unchanged" | "succeeded")
        ) && one["updateState"]["finishedAt"]
            .as_str()
            .is_some_and(|at| at >= after)
    }) {
        match newest
            .iter_mut()
            .find(|one| driver_of(one) == driver_of(provider))
        {
            Some(current) if finished(provider) >= finished(current) => *current = provider,
            Some(_) => {}
            None => newest.push(provider),
        }
    }
    newest.retain(|one| !dismissed.contains(&terminal_key(one)));
    let of = |status: &str| -> Vec<&Value> {
        { newest.iter().copied() }
            .filter(|one| one["updateState"]["status"] == status)
            .collect()
    };
    let identity = |those: &[&Value]| {
        let mut keys: Vec<String> = those.iter().map(|one| terminal_key(one)).collect();
        keys.sort();
        keys
    };
    let version = |value: &str| {
        if value.starts_with('v') {
            value.to_owned()
        } else {
            format!("v{value}")
        }
    };
    let mut pills: Vec<(String, Pill)> = Vec::new();
    let latest = |those: &[&Value]| {
        { those.iter().map(|one| finished(one)) }
            .max()
            .unwrap_or_default()
            .to_owned()
    };
    let failed = of("failed");
    if let Some(first) = failed.first() {
        let name = driver_name(driver_of(first));
        let title = match (
            failed.len(),
            first["versionAdvisory"]["latestVersion"].as_str(),
        ) {
            (1, Some(latest)) => format!("{name} {} update failed", version(latest)),
            (1, None) => format!("{name} update failed"),
            (count, _) => format!("{count} provider updates failed"),
        };
        let said = (failed.len() == 1)
            .then(|| text(&first["updateState"], "message"))
            .flatten()
            .filter(|message| !message.is_empty());
        let description = said.unwrap_or_else(|| {
            format!(
                "{} failed to update. Check provider settings for details.",
                names(&failed)
            )
        });
        pills.push((
            latest(&failed),
            Pill {
                tone: Tone::Error,
                title,
                description,
                keys: identity(&failed),
                passes: false,
            },
        ));
    }
    let unchanged = of("unchanged");
    if let Some(first) = unchanged.first() {
        let one = unchanged.len() == 1;
        pills.push((
            latest(&unchanged),
            Pill {
                tone: Tone::Warning,
                title: if one {
                    format!("{} still needs an update", driver_name(driver_of(first)))
                } else {
                    format!("{} providers still need updates", unchanged.len())
                },
                description: format!(
                    "{} still {} outdated. Review provider settings for details.",
                    names(&unchanged),
                    if one { "appears" } else { "appear" }
                ),
                keys: identity(&unchanged),
                passes: false,
            },
        ));
    }
    let succeeded = of("succeeded");
    if let Some(first) = succeeded.first() {
        let title = if succeeded.len() == 1 {
            let name = driver_name(driver_of(first));
            let new = first["installedVersion"]
                .as_str()
                .or(first["version"].as_str());
            match new.filter(|new| !new.is_empty()) {
                Some(new) => format!("{name} updated: {}", version(new)),
                None => format!("{name} updated"),
            }
        } else {
            format!("{} providers updated", succeeded.len())
        };
        let mut notices: Vec<String> = Vec::new();
        for notice in succeeded.iter().filter_map(|one| restart_notice(one)) {
            if !notices.contains(&notice) {
                notices.push(notice);
            }
        }
        let fallback = if succeeded.len() == 1 {
            NEW_SESSIONS
        } else {
            NEW_SESSIONS_MANY
        };
        pills.push((
            latest(&succeeded),
            Pill {
                tone: Tone::Success,
                title,
                description: if notices.is_empty() {
                    fallback.to_owned()
                } else {
                    notices.join("\n")
                },
                keys: identity(&succeeded),
                passes: true,
            },
        ));
    }
    // Stable: with the same time the worse news stays first.
    pills.sort_by(|a, b| b.0.cmp(&a.0));
    pills.into_iter().next().map(|(_, pill)| pill)
}

/// How one update of "Update all" went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ran {
    Updated {
        driver: String,
        message: Option<String>,
    },
    Failed(String),
    /// The connection broke while it ran.
    Unknown(String),
}

/// How the message after "Update all" is coloured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Told {
    Success,
    Warning,
    Error,
}

/// `getProviderUpdateRunOutcome`.
#[must_use]
pub fn ran(driver: &str, instance: &str, machine: &str, result: &Result<Value, Refusal>) -> Ran {
    let label = driver_name(driver);
    let answer = match result {
        Ok(answer) => answer,
        Err(refusal) if lost(refusal) => {
            return Ran::Unknown(format!("{label}: {MAY_STILL_RUN}\n{machine}"));
        }
        Err(refusal) => return Ran::Failed(format!("{label}: {}\n{machine}", words(refusal))),
    };
    let provider = all(&answer["providers"]).find(|one| one["instanceId"] == instance);
    let state = provider.map_or(&Value::Null, |one| &one["updateState"]);
    if state["status"] == "succeeded" {
        let notice = provider.and_then(restart_notice);
        Ran::Updated {
            driver: driver.to_owned(),
            message: notice.map(|notice| format!("{label}: {notice}\n{machine}")),
        }
    } else {
        let said = state["message"]
            .as_str()
            .unwrap_or("Provider update did not finish.");
        Ran::Failed(format!("{label}: {said}\n{machine}"))
    }
}

/// The message after "Update all": how it went, its title and words
/// (`getProviderUpdateRunToastView`).
#[must_use]
pub fn run_summary(runs: &[Ran]) -> Option<(Told, String, String)> {
    if runs.is_empty() {
        return None;
    }
    let mut failures = Vec::new();
    let mut unknown = Vec::new();
    let mut successes: Vec<&String> = Vec::new();
    let mut updated = HashSet::new();
    for run in runs {
        match run {
            Ran::Failed(line) => failures.push(line.clone()),
            Ran::Unknown(line) => unknown.push(line.clone()),
            Ran::Updated { driver, message } => {
                updated.insert(driver.as_str());
                if let Some(message) = message
                    && !successes.contains(&message)
                {
                    successes.push(message);
                }
            }
        }
    }
    if failures.is_empty() && !unknown.is_empty() {
        let title = if unknown.len() == 1 {
            "A provider update may still be running".to_owned()
        } else {
            "Provider updates may still be running".to_owned()
        };
        unknown.extend(successes.into_iter().cloned());
        return Some((Told::Warning, title, unknown.join("\n")));
    }
    if failures.is_empty() {
        let count = updated.len();
        let title = if count == 1 {
            "Provider updated".to_owned()
        } else {
            format!("{count} providers updated")
        };
        let words = if successes.is_empty() {
            if count == 1 {
                NEW_SESSIONS.to_owned()
            } else {
                NEW_SESSIONS_MANY.to_owned()
            }
        } else {
            successes
                .iter()
                .map(|one| one.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        };
        return Some((Told::Success, title, words));
    }
    let title = if failures.len() < runs.len() {
        format!(
            "{} of {} provider updates failed",
            failures.len(),
            runs.len()
        )
    } else if runs.len() == 1 {
        "Provider update failed".to_owned()
    } else {
        "Provider updates failed".to_owned()
    };
    failures.extend(unknown);
    failures.extend(successes.into_iter().cloned());
    Some((Told::Error, title, failures.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expected() -> Value {
        serde_json::from_str(include_str!("../tests/upstream/expected/updates.json"))
            .expect("recorded answers")
    }

    fn list<'a>(value: &'a Value, key: &str) -> &'a Vec<Value> {
        value[key].as_array().expect("a list")
    }

    fn str<'a>(value: &'a Value, key: &str) -> &'a str {
        value[key].as_str().unwrap_or_default()
    }

    #[test]
    fn the_app_is_of_the_version_the_server_says_it_is() {
        let server = include_str!("../../../../crates/talia-web/src/environment.rs");
        let line = format!("pub const SERVER_VERSION: &str = \"{APP_VERSION}\";");
        assert!(server.contains(&line), "{line} is not the server's");
    }

    #[test]
    fn versions_and_commands_are_the_web_apps() {
        let expected = expected();
        for one in list(&expected, "mismatches") {
            let said = behind(str(one, "server"), str(one, "app")).is_some();
            assert_eq!(said, one["behind"] == true, "{one}");
        }
        for one in list(&expected, "tracks") {
            let said = crosses_track(str(one, "from"), str(one, "to"));
            assert_eq!(said, one["crosses"] == true, "{one}");
        }
        for one in list(&expected, "commands") {
            let said = manual_command(str(one, "target"), &one["installation"]);
            assert_eq!(said, str(one, "command"), "{one}");
        }
    }

    /// The sentences are the ones that the web app's code was asked about, too.
    #[test]
    fn a_newer_talia_that_waits_is_offered_by_its_own_version() {
        let all = include_str!("../../../../crates/talia-service/tests/upstream/offer.json");
        let all: Value = serde_json::from_str(all).expect("recorded answers");
        let mut offers = Vec::new();
        for one in list(&all, "cases") {
            let config = json!({"environment": {
                "serverVersion": one["version"], "capabilities": one["capabilities"],
            }});
            let offer = offer(&config, APP_VERSION, None);
            assert_eq!(offer.is_some(), one["button"] != "none", "{one}");
            offers.extend(offer);
        }
        let to: Vec<&str> = offers.iter().map(|offer| offer.to.as_str()).collect();
        assert_eq!(to, ["0.5.0", "0.5.0-nightly.20261223.1"]);
        for offer in offers {
            let runs = Way::Run {
                method: Method::BootService,
                progress: true,
            };
            assert_eq!(offer.way, runs, "{}", offer.from);
        }
    }

    #[test]
    fn what_a_provider_offers_is_what_the_web_app_offers() {
        let expected = expected();
        for one in list(&expected, "cards") {
            let provider = &one["provider"];
            let shown = advisory(provider).map(|shown| {
                json!({"title": shown.title, "detail": shown.detail,
                    "updateCommand": shown.command, "targetVersion": shown.target,
                    "emphasis": if shown.strong { "strong" } else { "normal" }})
            });
            assert_eq!(json!(shown), one["shown"], "{provider}");
            assert_eq!(
                offered(provider).is_some(),
                one["button"] == true,
                "{provider}"
            );
        }
        for one in list(&expected, "clicks") {
            let found: Vec<&str> = { one_click(&one["providers"]).into_iter() }
                .map(|one| str(one, "instanceId"))
                .collect();
            assert_eq!(json!(found), one["instances"], "{one}");
        }
    }

    #[test]
    fn the_pill_says_what_the_web_apps_says() {
        let expected = expected();
        for one in list(&expected, "pills") {
            let dismissed = list(one, "dismissed");
            let dismissed = { dismissed.iter() }
                .filter_map(|key| key.as_str().map(str::to_owned))
                .collect();
            let said = pill(&one["providers"], str(one, "after"), &dismissed).map(|pill| {
                let tone = match pill.tone {
                    Tone::Loading => "loading",
                    Tone::Warning => "warning",
                    Tone::Error => "error",
                    Tone::Success => "success",
                };
                json!({"tone": tone, "title": pill.title, "description": pill.description,
                    "keys": pill.keys, "passes": pill.passes})
            });
            assert_eq!(json!(said), one["view"], "{one}");
        }
        for one in list(&expected, "summaries") {
            let runs: Vec<Ran> = { list(one, "runs").iter() }
                .map(|run| {
                    let result = match run.get("error") {
                        Some(error) => Err(Refusal {
                            tag: str(error, "_tag").to_owned(),
                            text: error.to_string(),
                        }),
                        None => Ok(run["answer"].clone()),
                    };
                    ran(
                        str(run, "driver"),
                        str(run, "instance"),
                        str(run, "machine"),
                        &result,
                    )
                })
                .collect();
            let said = run_summary(&runs).map(|(told, title, words)| {
                let kind = match told {
                    Told::Success => "success",
                    Told::Warning => "warning",
                    Told::Error => "error",
                };
                json!({"type": kind, "title": title, "description": words})
            });
            assert_eq!(json!(said), one["view"], "{one}");
        }
    }

    fn server(method: &str, version: &str) -> Value {
        json!({"environment": {"serverVersion": version, "capabilities": {
            "serverSelfUpdate": method, "serverSelfUpdateProgress": true,
            "serverUpdateThreadContinuation": true}}})
    }

    #[test]
    fn an_old_server_is_offered_what_it_can_do() {
        let run = offer(&server("respawn", "0.1.16"), "0.1.17", None).expect("behind");
        assert_eq!((run.from.as_str(), run.to.as_str()), ("0.1.16", "0.1.17"));
        let way = Way::Run {
            method: Method::Respawn,
            progress: true,
        };
        assert_eq!(run.way, way);
        assert!(run.continues);
        assert_eq!(offer(&server("respawn", "0.1.17"), "0.1.17", None), None);
        let desktop = offer(&server("desktop-managed", "0.1.16"), "0.1.17", None).expect("behind");
        assert!(matches!(desktop.way, Way::Note(_)));
        let mut old = server("", "0.1.16");
        old["managedPolicy"] =
            json!({"organization": "Acme", "limits": {"updates": {"mode": "off"}}});
        old["environment"]["capabilities"]["serverInstallation"] = json!({"kind": "npx"});
        let copy = offer(&old, "0.1.17", None).expect("behind");
        assert_eq!(copy.denial.as_deref(), Some("Acme manages talia updates."));
        assert_eq!(
            copy.way,
            Way::Copy {
                command: "npx t3@0.1.17".into(),
                install: false
            }
        );
    }

    #[test]
    fn the_session_says_who_may_update() {
        let may = |session: Value| may_maintain(&session);
        assert!(may(
            json!({"authenticated": true, "permissions": ["environment:maintain"]})
        ));
        assert!(!may(json!({"authenticated": true, "permissions": [],
            "scopes": ["environment:maintain"]})));
        assert!(may(
            json!({"authenticated": true, "scopes": ["orchestration:operate"]})
        ));
        assert!(!may(
            json!({"authenticated": true, "scopes": ["orchestration:operate"],
            "auth": {"serverUpdateScope": "environment:maintain"}})
        ));
        assert!(!may(json!({"authenticated": false,
            "scopes": ["environment:maintain"]})));
    }

    #[test]
    fn the_end_of_an_update_is_the_new_version_or_a_sentence() {
        let ready = |version: &str, at: &str, outcome: Value| {
            let event = json!({"type": "ready", "payload": {"at": at,
                "environment": {"serverVersion": version}, "updateOutcome": outcome}});
            Ready::read(&event).expect("ready")
        };
        let plain = Accepted::read(&json!({"targetVersion": "2.0.0", "method": "respawn"}))
            .expect("accepted");
        assert!(!ready("1.0.0", "b", json!(null)).ends(&plain, Some("a")));
        assert!(ready("2.0.0", "b", json!(null)).ends(&plain, Some("a")));
        let launched = Accepted::read(
            &json!({"targetVersion": "2.0.0", "method": "boot-service", "updateId": "u"}),
        )
        .expect("accepted");
        let back = ready("1.0.0", "b", json!(null));
        assert!(back.ends(&launched, Some("a")));
        assert!(!back.ends(&launched, Some("b")));
        assert!(
            back.check(&launched)
                .unwrap_err()
                .starts_with("The service launcher")
        );
        let rolled = ready(
            "1.0.0",
            "b",
            json!({"id": "u", "status": "rolled-back", "targetVersion": "2.0.0",
                "reason": "It did not start."}),
        );
        assert_eq!(rolled.check(&launched), Err("It did not start.".to_owned()));
        let done = ready(
            "2.0.0",
            "b",
            json!({"id": "u", "status": "committed", "targetVersion": "2.0.0"}),
        );
        assert_eq!(done.check(&launched), Ok(()));
    }

    #[test]
    fn a_time_out_is_told_from_a_lost_connection_by_the_clients_words() {
        assert!(include_str!("client/act.rs").contains(TIMED_OUT));
    }

    #[test]
    fn a_refusal_is_said_as_upstream_says_it() {
        let refusal = |tag: &str, text: &str| Refusal {
            tag: tag.into(),
            text: text.into(),
        };
        let server = refusal(
            "ServerSelfUpdateError",
            r#"{"_tag":"ServerSelfUpdateError","reason":"No."}"#,
        );
        assert_eq!(words(&server), "Server update failed: No.");
        let provider = refusal(
            "ServerProviderUpdateError",
            r#"{"provider":"codex","reason":"No."}"#,
        );
        assert_eq!(words(&provider), "Provider update failed for codex: No.");
        let setup = refusal(
            "ProviderSetupError",
            r#"{"instanceId":"codex","operation":"install","detail":"Busy."}"#,
        );
        assert_eq!(words(&setup), "Busy.");
        assert_eq!(
            words(&refusal(NOT_REACHED, "Not connected.")),
            "Not connected."
        );
        assert!(!lost(&refusal(NOT_REACHED, "Not connected.")));
        assert!(lost(&refusal(NOT_REACHED, "The connection broke.")));
    }

    #[test]
    fn what_an_installer_printed_loses_its_terminal_codes_and_its_middle() {
        assert_eq!(
            readable("\u{1b}]0;title\u{7}\u{1b}[31mno\u{1b}[0m\u{8}\r\n"),
            "no"
        );
        assert_eq!(readable("10%\r55%\r100%\r\ndone\n"), "100%\ndone");
        let many: Vec<String> = (1..=20).map(|n| n.to_string()).collect();
        assert_eq!(
            readable(&many.join("\n")),
            "1\n2\n3\n4\n5\n6\n7\n8\n…\n17\n18\n19\n20"
        );
        assert_eq!(readable(&"é".repeat(9000)).chars().count(), 2003);
    }

    #[test]
    fn a_lost_update_of_all_is_not_said_to_have_failed() {
        let lost = Refusal {
            tag: NOT_REACHED.into(),
            text: "The connection broke before the server answered.".into(),
        };
        let run = ran("codex", "codex", "box", &Err(lost));
        let (told, title, words) = run_summary(&[run]).expect("a message");
        assert_eq!(told, Told::Warning);
        assert_eq!(title, "A provider update may still be running");
        assert!(words.contains(MAY_STILL_RUN), "{words}");
    }

    /// A server of talia, with what it says of how it was installed.
    fn talia(version: &str, installation: &Value) -> Value {
        let mut all = json!({"kind": "talia"});
        for (key, value) in installation.as_object().expect("an object") {
            all[key] = value.clone();
        }
        json!({"environment": {"serverVersion": version,
            "capabilities": {"serverInstallation": all}}})
    }

    #[test]
    fn a_server_that_cannot_be_asked_is_updated_by_its_machine_or_by_a_person() {
        let way = |said: &Value, goal: Option<&str>, ours: bool| {
            unasked(&said["environment"], APP_VERSION, goal, ours)
        };
        let copy = |command: &str| Way::Copy {
            command: command.to_owned(),
            install: true,
        };
        let ssh = Way::Run {
            method: Method::Ssh,
            progress: false,
        };
        let (goal, nightly) = (Some("0.5.0"), Some("0.5.0-nightly.20261227.1"));
        let known = talia(APP_VERSION, &json!({"release": "0.4.0"}));
        // Nothing was heard of it yet: it is one of talia.
        for said in [&Value::Null, &known] {
            assert_eq!(way(said, goal, true), ssh);
            assert_eq!(way(said, goal, false), copy(UPDATE_COMMAND));
            // An app from source knows no release to go to.
            assert_eq!(way(said, None, true), copy(UPDATE_COMMAND));
        }
        // Its own channel may not have what this app needs, and over SSH it would stay on that.
        for ours in [true, false] {
            let other = copy("~/.local/share/talia-app/talia update --channel nightly");
            assert_eq!(way(&known, nightly, ours), other);
        }
        // Upstream's server has its own command, and one that is known in no other way none.
        let theirs = |kind: &str| {
            json!({"environment": {"serverVersion": "0.0.9",
                "capabilities": {"serverInstallation": {"kind": kind}}}})
        };
        let npx = Way::Copy {
            command: format!("npx t3@{APP_VERSION}"),
            install: false,
        };
        assert_eq!(way(&theirs("npx"), goal, false), npx);
        assert!(matches!(way(&theirs("desktop"), goal, false), Way::Note(_)));
    }

    #[test]
    fn a_server_of_talia_goes_to_the_apps_release() {
        const GOAL: Option<&str> = Some("0.1.0-rehearsal.40");
        let newest = |release: &str| json!({"release": release, "updatesTo": "newest"});
        let runs = Way::Run {
            method: Method::BootService,
            progress: true,
        };
        let old = talia(APP_VERSION, &newest("0.1.0-rehearsal.9"));
        let found = offer(&old, APP_VERSION, GOAL).expect("behind");
        assert_eq!(found.way, runs);
        assert_eq!(found.from, "talia 0.1.0-rehearsal.9");
        assert_eq!(Some(found.to.as_str()), GOAL);
        assert!(found.continues && found.talia);
        // An app from source knows no release to go to.
        assert_eq!(offer(&old, APP_VERSION, None), None);
        // From the names with a word to the whole ones, and not back.
        let whole = |release: &str, goal: &str| {
            offer(
                &talia(APP_VERSION, &newest(release)),
                APP_VERSION,
                Some(goal),
            )
            .map(|it| it.to)
        };
        for release in ["0.1.0-rehearsal.65", "0.1.0-rehearsal.88"] {
            assert_eq!(whole(release, "0.2.0").as_deref(), Some("0.2.0"));
        }
        assert_eq!(whole("0.2.0", "0.1.0-rehearsal.999"), None);
        assert_eq!(whole("0.2.9", "0.2.10").as_deref(), Some("0.2.10"));
        assert_eq!(whole("0.2.10", "0.2.9"), None);
        for release in ["0.1.0-rehearsal.40", "0.1.0-rehearsal.41"] {
            let as_new = talia(APP_VERSION, &newest(release));
            assert_eq!(offer(&as_new, APP_VERSION, GOAL), None, "{release}");
        }

        // One waits there: a newer one is taken, an older one is passed over where that is known.
        let mut waits = talia(
            "talia 0.1.0-rehearsal.9 (0.1.0-rehearsal.50 is ready)",
            &json!({}),
        );
        waits["environment"]["capabilities"]["serverSelfUpdate"] = json!("boot-service");
        let to = |config: &Value| offer(config, APP_VERSION, GOAL).expect("behind").to;
        assert_eq!(to(&waits), "0.1.0-rehearsal.50");
        waits["environment"]["serverVersion"] =
            json!("talia 0.1.0-rehearsal.9 (0.1.0-rehearsal.30 is ready)");
        assert_eq!(
            to(&waits),
            "0.1.0-rehearsal.30",
            "from before servers were told"
        );
        waits["environment"]["capabilities"]["serverInstallation"] =
            json!({"kind": "talia", "release": "0.1.0-rehearsal.9", "updatesTo": "newest"});
        assert_eq!(Some(to(&waits).as_str()), GOAL);
    }

    #[test]
    fn a_server_of_talia_that_cannot_says_why() {
        const GOAL: Option<&str> = Some("0.1.0-rehearsal.40");
        let note = |installation: Value| {
            let talia = talia(APP_VERSION, &installation);
            match offer(&talia, APP_VERSION, GOAL).expect("behind").way {
                Way::Note(why) => why,
                way => panic!("{way:?}"),
            }
        };
        let why = "This talia was built from source.";
        assert_eq!(note(json!({"cannotUpdate": why})), why);
        let by_hand = json!({"release": "0.1.0-rehearsal.9", "cannotUpdate": "By hand."});
        assert_eq!(note(by_hand), "By hand.");
        // From before it said anything of this.
        assert!(note(json!({})).starts_with("An older talia runs there."));
        let nightly = json!({"release": "0.1.0-nightly.20261201.1", "updatesTo": "newest"});
        assert!(note(nightly).contains("talia update --channel stable"));
    }

    #[test]
    fn a_server_that_this_app_started_over_ssh_goes_there_too() {
        const GOAL: Option<&str> = Some("0.1.0-rehearsal.40");
        const OLD: &str = "0.1.0-rehearsal.36";
        let by_hand =
            format!("{BY_HAND} Stop it, run `talia update` on that machine, and start it again.");
        let way = |installation: Value, ours: bool| {
            let talia = talia(APP_VERSION, &installation);
            offer_to(&talia, APP_VERSION, GOAL, ours).map(|offer| offer.way)
        };
        let over_ssh = Way::Run {
            method: Method::Ssh,
            progress: false,
        };
        let old = json!({"release": OLD, "cannotUpdate": by_hand});
        assert_eq!(way(old.clone(), true), Some(over_ssh.clone()));
        assert_eq!(way(old, false), Some(Way::Note(by_hand.clone())));
        // From before it said anything of this.
        assert_eq!(way(json!({}), true), Some(over_ssh));
        let new = json!({"release": "0.1.0-rehearsal.40", "cannotUpdate": by_hand});
        assert_eq!(way(new, true), None);

        // One that can be asked is, and every other reason stands.
        let asked = way(json!({"release": OLD, "updatesTo": "newest"}), true);
        assert!(matches!(
            asked,
            Some(Way::Run {
                method: Method::BootService,
                ..
            })
        ));
        for why in [
            "This talia was built from source.",
            "Acme manages T3 Code updates.",
            "talia was started by hand in a terminal there.",
        ] {
            let said = way(json!({"release": OLD, "cannotUpdate": why}), true);
            assert_eq!(said, Some(Way::Note(why.to_owned())));
        }
        let nightly = json!({"release": "0.1.0-nightly.20261201.1", "cannotUpdate": by_hand});
        assert!(matches!(way(nightly, true), Some(Way::Note(why)) if why.contains("--channel")));
    }

    #[test]
    fn a_talia_that_is_ready_says_its_release() {
        let environment = &talia("0.1.17", &json!({"release": "0.2.0"}))["environment"];
        let ready = json!({"type": "ready", "payload": {"at": "b", "environment": environment}});
        let ready = Ready::read(&ready).expect("ready");
        assert_eq!(ready.release.as_deref(), Some("0.2.0"));
    }

    #[test]
    fn an_answer_lost_during_the_download_ends_with_the_word_on_that_update() {
        let progress = json!({"stage": "downloading", "updateId": "this"});
        let accepted = Accepted::unheard("0.1.0-rehearsal.40", &progress);
        let ready = |status: &str| {
            Ready::read(&json!({"type": "ready", "payload": {"at": "b",
                "environment": {"serverVersion": "0.1.17"}, "updateOutcome": {"id": "this",
                "status": status, "targetVersion": "0.1.17", "reason": "No."}}}))
            .expect("ready")
        };
        assert!(ready("committed").ends(&accepted, None));
        assert_eq!(ready("committed").check(&accepted), Ok(()));
        assert_eq!(ready("rolled-back").check(&accepted), Err("No.".to_owned()));
    }

    #[test]
    fn an_update_that_somebody_else_began_ends_with_that_version_or_without_it() {
        let accepted = Accepted::joined("0.2.0", true);
        let ready = |at: &str, release: &str, outcome: Value| {
            let environment = &talia("0.1.17", &json!({"release": release}))["environment"];
            let ready = json!({"type": "ready", "payload": {"at": at, "environment": environment,
                "updateOutcome": outcome}});
            Ready::read(&ready).expect("ready")
        };
        assert!(!ready("a", "0.1.0", Value::Null).ends(&accepted, Some("a")));
        assert!(!ready("a", "0.1.0", Value::Null).ends(&accepted, None));
        for release in ["0.2.0", "0.3.0"] {
            let new = ready("b", release, Value::Null);
            assert!(new.ends(&accepted, None));
            assert_eq!(new.check(&accepted), Ok(()));
        }
        let failed = json!({"id": "x", "status": "rolled-back", "reason": "It did not start."});
        let old = ready("b", "0.1.0", failed);
        assert!(old.ends(&accepted, Some("a")));
        assert_eq!(old.check(&accepted), Err("It did not start.".to_owned()));
        // A talia from before `release` compares as newer than the release it is to go to.
        for version in ["0.1.17", "talia 0.3.0 (0.4.0 is ready)"] {
            let ready = |at: &str| {
                let environment = json!({ "serverVersion": version });
                let payload = json!({"at": at, "environment": environment});
                Ready::read(&json!({"type": "ready", "payload": payload})).expect("ready")
            };
            let accepted = Accepted::joined("0.1.0-rehearsal.40", true);
            assert!(!ready("a").ends(&accepted, Some("a")), "{version}");
            assert!(ready("b").ends(&accepted, Some("a")), "{version}");
            assert!(ready("b").check(&accepted).is_err(), "{version}");
        }
        // Upstream's says only that.
        let upstream = json!({"at": "a", "environment": {"serverVersion": "0.1.18"}});
        let upstream = Ready::read(&json!({"type": "ready", "payload": upstream})).expect("ready");
        assert!(upstream.ends(&Accepted::joined("0.1.18", false), Some("a")));
        assert!(!upstream.ends(&Accepted::joined("0.1.19", false), Some("a")));
        let refusal = |reason: &str| Refusal {
            tag: "ServerSelfUpdateError".to_owned(),
            text: json!({ "reason": reason }).to_string(),
        };
        assert!(is_at_one(&refusal(
            "A server update is already in progress."
        )));
        assert!(!is_at_one(&refusal("There is no room.")));
    }

    #[test]
    fn a_server_that_says_nothing_yet_has_not_reached_anything() {
        let at = |release: &str| {
            talia(
                "0.1.17",
                &json!({"release": release, "updatesTo": "newest"}),
            )
        };
        assert!(!reached(&Value::Null, "0.1.17", Some("0.2.0")));
        assert!(!reached(&at("0.1.0"), "0.1.17", Some("0.2.0")));
        assert!(reached(&at("0.2.0"), "0.1.17", Some("0.2.0")));
        assert!(reached(&at("0.3.0"), "0.1.17", Some("0.2.0")));
    }

    /// Review of 8c6c3a3f8: asserts what is right, and fails there. What talia's server says
    /// today: no `serverSelfUpdate`, no `serverInstallation`.
    #[test]
    fn review_an_old_talia_is_not_told_to_run_t3() {
        let talia = json!({"environment": {"serverVersion": "0.1.17", "capabilities": {
            "repositoryIdentity": true, "npmReleaseLookup": true}}});
        let offer = offer(&talia, "0.1.18", None).expect("behind");
        assert!(matches!(offer.way, Way::Note(_)), "{:?}", offer.way);
    }
}
