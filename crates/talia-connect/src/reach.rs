//! Whether other devices reach this server through its tunnel, and if not, why
//! and what helps. Upstream: `cloud/ConnectReachability.ts`. Looked at when an
//! app asks, when the tunnel changes, and every few minutes.

use std::borrow::Cow;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use talia_kernel::Env;
use talia_prims::{DateTimeUtc, timeout};
use talia_tunnel::{Held, Lent, Program};
use tokio::sync::Notify;

use crate::dead::Dead;
use crate::files::{Files, Link};
use crate::guide::Section;
use crate::overdue::{Asks, Since};
use crate::uptime::Uptime;

/// Of Cloudflare, where `cloudflared` connects to.
pub(crate) const EDGE_PORT: u16 = 7844;
/// A new name is known some seconds after its tunnel is open. Asked for before
/// that, this network's resolver would say for half an hour that there is none.
const KNOWN: Duration = Duration::from_secs(10);
const KNOWN_LOOK: Duration = Duration::from_secs(1);
/// Several connections come within a few seconds; they are one change.
const SETTLES: Duration = Duration::from_secs(3);
/// What fails behind the tunnel changes nothing at the tunnel.
const EVERY: Duration = Duration::from_mins(5);
/// Cloudflare can know the tunnel, and the network be back, a little after the
/// program says so, and nothing changes at the tunnel then.
const AGAIN: Duration = Duration::from_secs(15);
/// The program is started anew after this long without a connection, so one
/// that still has none then is stuck, not starting (`STALLED_CONNECTOR_AFTER`).
const STUCK_AFTER: Duration = Duration::from_mins(3);
/// How long a name has to be missing before it is asked for.
const NAMELESS_AFTER: Duration = Duration::from_mins(5);

/// What came of a request to this server the way a phone goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Endpoint {
    Status {
        status: u16,
        /// Cloudflare's own number, on one of its pages.
        cloudflare: Option<u16>,
    },
    /// The name is not known here. Whether it is elsewhere, if that is known.
    NoName(Option<bool>),
    Late,
    Failed,
    NoNetwork,
}

/// What a check asks of the internet.
#[async_trait]
pub trait Outside: Send + Sync {
    /// Asks `host` which server it is.
    async fn endpoint(&self, host: &str) -> Endpoint;
    /// Whether the port of the tunnels answers.
    async fn edge(&self) -> bool;
    /// Whether the public DNS has `host`, if that could be asked.
    async fn has_name(&self, host: &str) -> Option<bool>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Cause {
    NotLinked,
    ConnectorNotRunning,
    ConnectorNotReady,
    EdgeUnreachable,
    NoConnector,
    OriginUnreachable,
    DnsFailed,
    Timeout,
    UnexpectedResponse,
}

impl Cause {
    pub(crate) fn section(self) -> Section {
        match self {
            Self::NotLinked => Section::Account,
            Self::ConnectorNotRunning | Self::ConnectorNotReady | Self::NoConnector => {
                Section::Tunnel
            }
            Self::EdgeUnreachable => Section::Port,
            Self::OriginUnreachable | Self::UnexpectedResponse => Section::Answer,
            Self::DnsFailed | Self::Timeout => Section::Address,
        }
    }

    /// Whether a new tunnel can look so at first, until Cloudflare and everybody's DNS know it.
    pub(crate) fn passes(self) -> bool {
        matches!(
            self,
            Self::ConnectorNotReady | Self::NoConnector | Self::DnsFailed
        )
    }
}

/// `EnvironmentConnectReachability`. Read by the commands, which ask the server that runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Reached {
    Reachable {
        checked_at: DateTimeUtc,
        ready_connections: u32,
        protocol: Option<Cow<'static, str>>,
    },
    Unreachable {
        checked_at: DateTimeUtc,
        cause: Cause,
        reason: String,
        hint: Option<Cow<'static, str>>,
        fix: String,
    },
}

/// What one check learned. What it did not ask is `None`.
#[derive(Clone, Debug)]
struct Facts {
    has_tunnel: bool,
    program: Option<Program>,
    endpoint: Option<Endpoint>,
    edge: Option<bool>,
    /// The edge has been reachable without a connection for [`STUCK_AFTER`].
    stuck: bool,
}

/// What the service is to be asked, after a check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wanted {
    /// Public DNS lost the name of the tunnel.
    Name,
    /// The tunnel does not get through.
    Tunnel,
}

pub(crate) const RESTART: &str = "Restart talia. If it stays, run `talia connect` again.";

/// `classifyReachability`, with what helps in talia. An app goes by the cause;
/// the words are for people, who have a `talia` here and not a `t3`.
fn why(facts: &Facts) -> Option<(Cause, String, &'static str, Option<&'static str>)> {
    let said = |cause, reason: &str, fix| Some((cause, reason.to_owned(), fix, None));
    if !facts.has_tunnel {
        return said(
            Cause::NotLinked,
            "The server has not set up a Talia Connect tunnel.",
            "Switch Talia Connect on in the app, or run `talia connect` on this machine.",
        );
    }
    let Some(program) = &facts.program else {
        return said(
            Cause::ConnectorNotRunning,
            "The tunnel client (cloudflared) is not running.",
            "Run `talia connect status` on this machine. It says why.",
        );
    };
    let status = match facts.endpoint {
        Some(Endpoint::Status { status: 200, .. }) => return None,
        Some(Endpoint::Status { status, .. }) => Some(status),
        _ => None,
    };
    if facts.endpoint == Some(Endpoint::NoNetwork) {
        return said(
            Cause::Timeout,
            "The network is unreachable from this machine.",
            "Wait for this machine to reconnect to the network.",
        );
    }
    // Only TCP is tried. With connections, or when something else is known to be
    // wrong, a no would hide the real cause.
    if facts.edge == Some(false)
        && status != Some(502)
        && program.connections == 0
        && !matches!(facts.endpoint, Some(Endpoint::NoName(_)))
    {
        return Some((
            Cause::EdgeUnreachable,
            format!("Cloudflare's tunnel port ({EDGE_PORT}) times out from this machine."),
            "Allow outbound TCP and UDP port 7844, or turn off the VPN or firewall that blocks it.",
            Some("A VPN, proxy, or firewall may block it."),
        ));
    }
    if status == Some(502) {
        return said(
            Cause::OriginUnreachable,
            "The tunnel is up, but it cannot reach the talia server on this machine.",
            "Restart talia so the tunnel uses the port the server listens on.",
        );
    }
    if facts.stuck {
        return Some((
            Cause::ConnectorNotReady,
            format!(
                "cloudflared can reach Cloudflare's tunnel port ({EDGE_PORT}), but has not \
                 connected for over 3 minutes."
            ),
            "talia asks Talia Connect for the tunnel again. If it stays, check the server log, \
             and any antivirus or proxy that inspects TLS.",
            Some(
                "Cloudflare may be rejecting the tunnel, or this machine may be stuck verifying \
                 Cloudflare's certificate.",
            ),
        ));
    }
    let Some(endpoint) = facts.endpoint.filter(|_| program.connections > 0) else {
        return said(
            Cause::ConnectorNotReady,
            "cloudflared has not connected to Cloudflare yet.",
            "Wait a minute. If it stays, check the network and the server log.",
        );
    };
    match endpoint {
        Endpoint::Status {
            status: 530,
            cloudflare: None | Some(1033),
        } => said(
            Cause::NoConnector,
            "Cloudflare has no live connection from this machine for the tunnel.",
            RESTART,
        ),
        Endpoint::Status {
            status: 530,
            cloudflare: Some(1016),
        } => said(
            Cause::DnsFailed,
            "The Talia Connect address no longer points to this machine's tunnel (Cloudflare \
             error 1016). Talia Connect may have removed this environment.",
            "Link this environment again. Turn Talia Connect off and on in Settings > Sharing & \
             access, or run `talia connect`.",
        ),
        Endpoint::Status { status, cloudflare } => {
            let code = cloudflare.map(|code| format!(" (Cloudflare error {code})"));
            let code = code.unwrap_or_default();
            let reason = format!("The Talia Connect address answered with HTTP {status}{code}.");
            said(Cause::UnexpectedResponse, &reason, RESTART)
        }
        Endpoint::NoName(Some(true)) => said(
            Cause::DnsFailed,
            "The Talia Connect address resolves in public DNS, but this network's DNS still has \
             an old cached answer that it does not exist.",
            "Wait. The cached answer usually clears within about 30 minutes.",
        ),
        Endpoint::NoName(Some(false)) => said(
            Cause::DnsFailed,
            "The Talia Connect address is missing from public DNS.",
            "Wait. talia asks Talia Connect by itself to publish it again, at first after 5 \
             minutes and then less often, and it can take 30 more to appear. If it stays, run \
             `talia connect unlink` and then `talia connect`.",
        ),
        Endpoint::NoName(None) => said(
            Cause::DnsFailed,
            "The Talia Connect address does not resolve from this machine.",
            "Check the DNS settings on this machine or its VPN.",
        ),
        Endpoint::Late | Endpoint::Failed | Endpoint::NoNetwork => said(
            Cause::Timeout,
            "The Talia Connect address did not answer from this machine.",
            "Check the network, VPN, or proxy on this machine.",
        ),
    }
}

fn classified(facts: &Facts, checked_at: DateTimeUtc, name: &dyn Fn(&str) -> String) -> Reached {
    match why(facts) {
        Some((cause, reason, fix, hint)) => Reached::Unreachable {
            checked_at,
            cause,
            reason,
            hint: hint.map(Cow::Borrowed),
            fix: name(fix),
        },
        None => Reached::Reachable {
            checked_at,
            ready_connections: facts.program.as_ref().map_or(0, |it| it.connections),
            protocol: facts
                .program
                .as_ref()
                .and_then(|it| it.protocol)
                .map(Cow::Borrowed),
        },
    }
}

/// Which tunnel a check was about: whether there is one, and the program.
type Checked = (bool, Option<u32>);

/// A look that a check asks for.
#[derive(Clone, Copy)]
struct Later {
    /// The number of that check.
    after: u64,
    at: Duration,
}

/// Takes a look that is due, and says which check asked for it.
fn due(later: &mut Option<Later>, now: Duration) -> Option<u64> {
    later.take_if(|later| later.at <= now).map(|it| it.after)
}

#[derive(Default)]
struct Memory {
    /// How many checks have begun: each has its number.
    begun: u64,
    /// The number of the check, and what it was about.
    latest: Option<(u64, Checked, Reached)>,
    dead: Dead,
    /// Since when the program of a tunnel has its name missing in public DNS,
    /// and since when the tunnel does not get through.
    nameless: Since<u32>,
    unconnected: Since<String>,
    /// How often each may be asked.
    for_name: Asks,
    for_tunnel: Asks,
    /// What the service is to be asked about the host.
    wanted: Option<(String, Wanted)>,
    /// Once more, if no other check has begun by then.
    again: Option<Later>,
    /// Whether Cloudflare still does not know the program.
    confirm: Option<Later>,
    /// Until when the name of the program's tunnel may still be on its way.
    known: Option<(u32, Duration)>,
}

impl Memory {
    fn asks(&mut self, wanted: Wanted) -> &mut Asks {
        match wanted {
            Wanted::Name => &mut self.for_name,
            Wanted::Tunnel => &mut self.for_tunnel,
        }
    }
}

pub(crate) struct Reach {
    files: Files,
    lent: Arc<Lent>,
    env: Env,
    outside: Arc<dyn Outside>,
    memory: Mutex<Memory>,
    /// A check asked for a look.
    asked: Notify,
    /// Puts a command that a text names as it is called on this machine.
    pub(crate) name: Box<dyn Fn(&str) -> String + Send + Sync>,
    pub(crate) uptime: Uptime,
}

impl Reach {
    pub(crate) fn new(files: Files, lent: Arc<Lent>, env: Env, outside: Arc<dyn Outside>) -> Self {
        Self {
            uptime: Uptime::new(files.clone(), env.clone()),
            files,
            lent,
            env,
            outside,
            memory: Mutex::default(),
            asked: Notify::new(),
            name: Box::new(str::to_owned),
        }
    }

    fn memory(&self) -> std::sync::MutexGuard<'_, Memory> {
        self.memory.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether a tunnel is held open, or was and its program has not ended yet.
    pub(crate) fn is_held(&self) -> bool {
        self.lent.held().borrow().is_some()
    }

    /// The program that holds the tunnel of `link` open.
    pub(crate) fn program(&self, link: Option<&Link>) -> Option<Program> {
        let tunnel = link?.tunnel.as_ref()?;
        let held = self.lent.held();
        let held = held.borrow();
        let ours = held.as_ref().filter(|held| held.id == tunnel.since);
        ours.and_then(|held| held.program.clone())
    }

    /// What the last check found, if it was about the tunnel there is now.
    pub(crate) fn latest(&self, link: Option<&Link>) -> Option<Reached> {
        let now = checked(link, self.program(link).as_ref());
        let latest = self.memory().latest.clone();
        latest
            .filter(|(_, about, _)| *about == now)
            .map(|(_, _, found)| found)
    }

    /// What the service is to be asked about the tunnel at `host`, until
    /// [`Self::asked`] or until a check says otherwise.
    pub(crate) fn wanted(&self, host: Option<&str>) -> Option<Wanted> {
        let memory = self.memory();
        let (about, wanted) = memory.wanted.as_ref()?;
        (host == Some(about.as_str())).then_some(*wanted)
    }

    /// The service is being asked: the next time waits.
    pub(crate) fn asked(&self, wanted: Wanted) {
        let now = self.env.clock.monotonic();
        let mut memory = self.memory();
        memory.wanted = None;
        memory.asks(wanted).sent(now);
    }

    /// Whether the tunnel of `link` has not got through for long, though the
    /// edge answers. The program that is started anew does not end that.
    fn is_stuck(&self, link: Option<&Link>, facts: &Facts) -> bool {
        let tunnel = link.and_then(|link| link.tunnel.as_ref());
        // Between two programs nothing is learned.
        if tunnel.is_some() && facts.program.is_none() {
            return false;
        }
        let not_through = facts
            .program
            .as_ref()
            .is_some_and(|program| program.connections == 0)
            && facts.edge == Some(true);
        let about = tunnel.filter(|_| not_through).map(|it| it.since.clone());
        let now = self.env.clock.monotonic();
        let lasted = self.memory().unconnected.lasted(about, now);
        lasted.is_some_and(|lasted| lasted >= STUCK_AFTER)
    }

    /// Waits for a new name, though not for long: the public DNS too can have
    /// heard of it too early.
    async fn is_known(&self, program: &Program, host: &str) {
        let now = self.env.clock.monotonic();
        let until = {
            let mut memory = self.memory();
            let known = memory.known.filter(|(pid, _)| *pid == program.pid);
            let known = known.unwrap_or((program.pid, now + KNOWN));
            memory.known = Some(known);
            known.1
        };
        let left = until.saturating_sub(now);
        if left.is_zero() {
            return;
        }
        let known = async {
            while self.outside.has_name(host).await == Some(false) {
                self.env.clock.sleep(KNOWN_LOOK).await;
            }
        };
        let _ = timeout(self.env.clock.as_ref(), left, known).await;
    }

    async fn facts(&self, link: Option<&Link>) -> Facts {
        let program = self.program(link);
        let host = link.and_then(|link| link.host.as_deref());
        let mut facts = Facts {
            has_tunnel: link.is_some_and(|link| link.tunnel.is_some()),
            program: program.clone(),
            endpoint: None,
            edge: None,
            stuck: false,
        };
        let Some(program) = program else {
            return facts;
        };
        if let Some(host) = host.filter(|_| program.connections > 0) {
            self.is_known(&program, host).await;
            facts.endpoint = Some(self.outside.endpoint(host).await);
        } else {
            facts.edge = Some(self.outside.edge().await);
        }
        facts
    }

    async fn link(&self) -> Option<Link> {
        let link = self.files.aside(Files::link).await;
        link.ok().flatten()
    }

    /// Looks now.
    pub(crate) async fn check(&self) -> Reached {
        self.look(true).await
    }

    /// Looks, and once more in a while where that can help, if `again` says so.
    async fn look(&self, again: bool) -> Reached {
        let number = {
            let mut memory = self.memory();
            memory.begun += 1;
            memory.begun
        };
        let link = self.link().await;
        let mut facts = self.facts(link.as_ref()).await;
        facts.stuck = self.is_stuck(link.as_ref(), &facts);
        let about = checked(link.as_ref(), facts.program.as_ref());
        let now = DateTimeUtc::now(self.env.clock.as_ref());
        let found = classified(&facts, now, &*self.name);
        // Without a tunnel nothing says whether others get here, so that this
        // server runs is enough.
        let reached = matches!(found, Reached::Reachable { .. });
        if reached || !facts.has_tunnel {
            self.uptime.is_on().await;
        }
        let now = self.env.clock.monotonic();
        let before = {
            let mut memory = self.memory();
            if reached {
                memory.dead.reached(number);
                memory.for_name.reached();
                memory.for_tunnel.reached();
            }
            // A slow older one does not take the place of a newer.
            if memory.latest.as_ref().is_some_and(|it| it.0 > number) {
                return found;
            }
            // Cloudflare has no connection of a program that says it has some.
            let dead = facts.program.as_ref().filter(|_| {
                let cause = Cause::NoConnector;
                matches!(&found, Reached::Unreachable { cause: it, .. } if *it == cause)
            });
            let dead = dead.map(|program| program.pid);
            let restart = |pid| self.lent.restart(pid);
            let after = number;
            let missing = facts.program.as_ref().filter(|program| {
                program.connections > 0 && facts.endpoint == Some(Endpoint::NoName(Some(false)))
            });
            let missing = missing.map(|program| program.pid);
            let nameless = memory.nameless.lasted(missing, now);
            let wanted = if nameless.is_some_and(|lasted| lasted >= NAMELESS_AFTER) {
                Some(Wanted::Name)
            } else {
                facts.stuck.then_some(Wanted::Tunnel)
            };
            let host = link.as_ref().and_then(|link| link.host.clone());
            let asked = host.zip(wanted);
            let due = asked.filter(|(_, wanted)| memory.asks(*wanted).is_due(now));
            memory.wanted = due;
            if let Some(at) = memory.dead.found(dead, number, now, restart) {
                memory.confirm = Some(Later { after, at });
            }
            if again && (dead.is_some() || facts.endpoint == Some(Endpoint::NoNetwork)) {
                let at = now + AGAIN;
                memory.again = Some(Later { after, at });
            }
            memory.latest.replace((number, about, found.clone()))
        };
        self.asked.notify_one();
        self.log(before.map(|(_, _, before)| before).as_ref(), &found);
        found
    }

    fn log(&self, before: Option<&Reached>, found: &Reached) {
        let kind = |found: &Reached| match found {
            Reached::Reachable { .. } => None,
            Reached::Unreachable { cause, .. } => Some(*cause),
        };
        if before.is_some_and(|before| kind(before) == kind(found)) {
            return;
        }
        match found {
            Reached::Reachable { .. } => {
                tracing::info!("Other devices can reach this server through Talia Connect");
            }
            Reached::Unreachable {
                cause: Cause::NotLinked,
                ..
            } => {}
            Reached::Unreachable {
                cause, reason, fix, ..
            } => {
                let more = cause.section().more();
                tracing::warn!("Other devices cannot reach this server. {reason} {fix} {more}");
            }
        }
    }

    /// Looks by itself, for as long as it is polled.
    pub(crate) async fn watch(&self) {
        let mut held = self.lent.held();
        // What tells one tunnel from another, and how it is.
        let of = |held: &Option<Held>| {
            let held = held.as_ref()?;
            let program = held.program.as_ref();
            Some((
                held.id.clone(),
                program.map(|it| (it.pid, it.connections, it.protocol)),
            ))
        };
        let clock = &self.env.clock;
        let mut seen = None;
        // When the tunnel last changed, and that is not looked at yet.
        let mut changed = None;
        let mut every = clock.monotonic() + EVERY;
        loop {
            let now = of(&held.borrow_and_update());
            // A connection that came and went between two checks is one all the same.
            let program = now.as_ref().and_then(|(_, program)| *program);
            if program.is_some_and(|(_, connections, _)| connections > 0) {
                self.memory().unconnected = Since::default();
            }
            if now != seen {
                seen = now;
                changed = Some(clock.monotonic() + SETTLES);
            }
            let next = self.next().into_iter().chain(changed);
            let next = next.fold(every, Duration::min);
            tokio::select! {
                () = clock.sleep(next.saturating_sub(clock.monotonic())) => {}
                Ok(()) = held.changed() => continue,
                () = self.asked.notified() => continue,
            }
            let now = clock.monotonic();
            let settled = changed.take_if(|at| *at <= now).is_some();
            let regular = every <= now;
            if regular {
                every = now + EVERY;
            }
            let again = if settled || regular {
                // It can make another that is due needless, so that one is next.
                Some(true)
            } else {
                self.later(now)
            };
            if let Some(again) = again.filter(|_| seen.is_some()) {
                self.look(again).await;
            } else if regular && self.link().await.is_none_or(|it| it.tunnel.is_none()) {
                self.uptime.is_on().await;
            }
        }
    }

    /// When a look that a check asked for is due.
    fn next(&self) -> Option<Duration> {
        let memory = self.memory();
        let asked = [memory.again, memory.confirm];
        asked.into_iter().flatten().map(|it| it.at).min()
    }

    /// Whether one is due now that is still wanted, and if so, whether it may
    /// look once more.
    fn later(&self, now: Duration) -> Option<bool> {
        let mut memory = self.memory();
        let again = due(&mut memory.again, now).is_some_and(|after| after == memory.begun);
        let confirm = due(&mut memory.confirm, now);
        let confirm = confirm.is_some_and(|after| memory.dead.began_with(after));
        (again || confirm).then_some(confirm)
    }
}

fn checked(link: Option<&Link>, program: Option<&Program>) -> Checked {
    let has_tunnel = link.is_some_and(|link| link.tunnel.is_some());
    (has_tunnel, program.map(|program| program.pid))
}

#[cfg(test)]
mod times;

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn endpoint(recorded: &Value) -> Option<Endpoint> {
        let number = |name: &str| recorded[name].as_u64().map(|it| it.try_into().unwrap());
        Some(match recorded["kind"].as_str()? {
            "status" => Endpoint::Status {
                status: number("status").unwrap(),
                cloudflare: recorded["cloudflareError"]
                    .as_str()
                    .map(|code| code.parse().unwrap()),
            },
            "dns_failed" => Endpoint::NoName(recorded["existsPublicly"].as_bool()),
            "timeout" => Endpoint::Late,
            "network_error" => Endpoint::Failed,
            "network_unreachable" => Endpoint::NoNetwork,
            other => panic!("{other}"),
        })
    }

    #[test]
    fn what_was_found_means_what_it_means_to_upstream() {
        let recorded = include_str!("../tests/upstream/expected/routes.json");
        let recorded: Value = serde_json::from_str(recorded).unwrap();
        let at = recorded["reachability"]["at"].as_str().unwrap();
        let at = DateTimeUtc::parse(at).unwrap();
        let found = recorded["reachability"]["found"].as_array().unwrap();
        assert_eq!(found.len(), 86);
        for one in found {
            let facts = &one["facts"];
            let connector = &facts["connector"];
            let program = connector.is_object().then(|| Program {
                pid: 1,
                connections: connector["readyConnections"]
                    .as_u64()
                    .unwrap()
                    .try_into()
                    .unwrap(),
                connected: true,
                protocol: Some("quic"),
            });
            let ours = classified(
                &Facts {
                    has_tunnel: facts["managedTunnelConfigured"] == true,
                    program,
                    endpoint: endpoint(&facts["endpoint"]),
                    edge: facts["edgeReachable"].as_bool(),
                    stuck: false,
                },
                at,
                &str::to_owned,
            );
            let mut ours = serde_json::to_value(&ours).unwrap();
            // What helps is another command here.
            let mut theirs = one["result"].clone();
            for result in [&mut ours, &mut theirs] {
                if result["status"] == "unreachable" {
                    let fix = result.as_object_mut().unwrap().remove("fix").unwrap();
                    assert!(!fix.as_str().unwrap().is_empty());
                }
            }
            let theirs = theirs.to_string();
            let theirs = theirs.replace("T3 Connect", "Talia Connect");
            let theirs = theirs.replace("T3 server", "talia server");
            // Not always so: the name can be lost after it was published.
            let theirs = theirs.replace(" The relay did not publish it.", "");
            let theirs: Value = serde_json::from_str(&theirs).unwrap();
            assert_eq!(ours, theirs, "{facts}");
        }
    }
}
