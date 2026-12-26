//! Whether other devices reach this server through its tunnel, and if not, why
//! and what helps. Upstream: `cloud/ConnectReachability.ts`. Looked at when an
//! app asks, when the tunnel changes, and every few minutes.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde::Serialize;
use talia_kernel::Env;
use talia_prims::{Clock, DateTimeUtc, timeout};
use talia_tunnel::{Held, Lent, Program};
use tokio::net::{TcpStream, lookup_host};
use url::Url;

use crate::files::{Files, Link};
use crate::web::{NoAnswer, Web};

/// Where `cloudflared` finds Cloudflare, over QUIC and HTTP/2 alike.
const EDGE: [&str; 2] = ["region1.v2.argotunnel.com", "region2.v2.argotunnel.com"];
const EDGE_PORT: u16 = 7844;
const EDGE_PATIENCE: Duration = Duration::from_secs(5);
const PATIENCE: Duration = Duration::from_secs(10);
/// By its number, so that the answer is not this machine's own resolver's.
const PUBLIC_DNS: &str = "https://1.1.1.1/dns-query";
const DNS_PATIENCE: Duration = Duration::from_secs(5);
/// A new name is known some seconds after its tunnel is open. Asked for before
/// that, this network's resolver would say for half an hour that there is none.
const KNOWN: Duration = Duration::from_secs(10);
const KNOWN_LOOK: Duration = Duration::from_secs(1);
/// Several connections come within a few seconds; they are one change.
const SETTLES: Duration = Duration::from_secs(3);
/// What fails behind the tunnel changes nothing at the tunnel.
const EVERY: Duration = Duration::from_mins(5);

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

pub(crate) struct Internet {
    pub web: Web,
    pub clock: Arc<dyn Clock>,
}

/// `error_code` of Cloudflare's page, as JSON or as text.
fn cloudflare_error(page: &str) -> Option<u16> {
    let page = page.to_ascii_lowercase();
    let mut rest = page.as_str();
    while let Some(at) = rest.find("error") {
        rest = &rest[at + "error".len()..];
        let code = rest.strip_prefix(['_', ' ']);
        let code = code.and_then(|rest| rest.strip_prefix("code"));
        let code = code.map(|rest| rest.strip_prefix('"').unwrap_or(rest));
        let code = code.and_then(|rest| rest.strip_prefix(':'));
        let digits = code.and_then(|rest| rest.trim_start().get(..4));
        if let Some(digits) = digits.filter(|it| it.bytes().all(|it| it.is_ascii_digit())) {
            return digits.parse().ok();
        }
    }
    None
}

#[async_trait]
impl Outside for Internet {
    async fn endpoint(&self, host: &str) -> Endpoint {
        let address = format!("https://{host}/.well-known/t3/environment");
        // A redirect is the answer: it is not followed.
        let kind = "application/json";
        match self.web.get_as(kind, &address, PATIENCE).await {
            Ok(answer) => Endpoint::Status {
                status: answer.status.as_u16(),
                cloudflare: (answer.status.as_u16() == 530)
                    .then(|| cloudflare_error(&answer.text()))
                    .flatten(),
            },
            Err(NoAnswer::Late) => Endpoint::Late,
            Err(NoAnswer::NoNetwork) => Endpoint::NoNetwork,
            Err(_) => {
                let looked = timeout(self.clock.as_ref(), PATIENCE, lookup_host((host, 443)));
                match looked.await {
                    Some(Err(error)) if is_no_such_name(&error) => {
                        Endpoint::NoName(self.has_name(host).await)
                    }
                    Some(Err(_)) => Endpoint::NoName(None),
                    _ => Endpoint::Failed,
                }
            }
        }
    }

    async fn edge(&self) -> bool {
        let opens = |host| async move {
            let opened = TcpStream::connect((host, EDGE_PORT));
            let opened = timeout(self.clock.as_ref(), EDGE_PATIENCE, opened).await;
            matches!(opened, Some(Ok(_)))
        };
        let (one, other) = tokio::join!(opens(EDGE[0]), opens(EDGE[1]));
        one || other
    }

    async fn has_name(&self, host: &str) -> Option<bool> {
        let asked = [("name", host), ("type", "A")];
        let address = Url::parse_with_params(PUBLIC_DNS, asked).ok()?;
        let kind = "application/dns-json";
        let answer = self.web.get_as(kind, address.as_str(), DNS_PATIENCE).await;
        let answer: serde_json::Value = answer.ok()?.json()?;
        match answer.get("Status")?.as_u64()? {
            0 => Some(true),
            3 => Some(false),
            _ => None,
        }
    }
}

/// The resolver said that there is no such name, and not that it cannot tell.
/// The words are those of the C library; there is no kind for it. Behind
/// systemd-resolved it can say "busy" instead.
fn is_no_such_name(error: &std::io::Error) -> bool {
    if error.kind() == std::io::ErrorKind::ResourceBusy {
        return true;
    }
    let said = error.to_string();
    ["not known", "No address associated"]
        .iter()
        .any(|words| said.contains(words))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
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

/// `EnvironmentConnectReachability`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Reached {
    Reachable {
        checked_at: DateTimeUtc,
        ready_connections: u32,
        protocol: Option<&'static str>,
    },
    Unreachable {
        checked_at: DateTimeUtc,
        cause: Cause,
        reason: String,
        hint: Option<&'static str>,
        fix: &'static str,
    },
}

/// What one check learned. What it did not ask is `None`.
#[derive(Clone, Debug)]
struct Facts {
    has_tunnel: bool,
    program: Option<Program>,
    endpoint: Option<Endpoint>,
    edge: Option<bool>,
}

const RESTART: &str = "Restart talia. If it stays, run `talia connect` again.";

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
            "The Talia Connect address is missing from public DNS. The relay did not publish it.",
            RESTART,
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

fn classified(facts: &Facts, checked_at: DateTimeUtc) -> Reached {
    match why(facts) {
        Some((cause, reason, fix, hint)) => Reached::Unreachable {
            checked_at,
            cause,
            reason,
            hint,
            fix,
        },
        None => Reached::Reachable {
            checked_at,
            ready_connections: facts.program.as_ref().map_or(0, |it| it.connections),
            protocol: facts.program.as_ref().and_then(|it| it.protocol),
        },
    }
}

/// Which tunnel a check was about: whether there is one, and the program.
type Checked = (bool, Option<u32>);

#[derive(Default)]
struct Memory {
    /// The number of the check, and what it was about.
    latest: Option<(u64, Checked, Reached)>,
    /// Until when the name of the program's tunnel may still be on its way.
    known: Option<(u32, Duration)>,
}

pub(crate) struct Reach {
    files: Files,
    lent: Arc<Lent>,
    env: Env,
    outside: Arc<dyn Outside>,
    count: AtomicU64,
    memory: Mutex<Memory>,
}

impl Reach {
    pub(crate) fn new(files: Files, lent: Arc<Lent>, env: Env, outside: Arc<dyn Outside>) -> Self {
        Self {
            files,
            lent,
            env,
            outside,
            count: AtomicU64::new(0),
            memory: Mutex::default(),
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

    /// Looks now.
    pub(crate) async fn check(&self) -> Reached {
        let number = self.count.fetch_add(1, Ordering::Relaxed) + 1;
        let files = self.files.clone();
        let link = tokio::task::spawn_blocking(move || files.link()).await;
        let link = link.ok().and_then(Result::ok).flatten();
        let facts = self.facts(link.as_ref()).await;
        let about = checked(link.as_ref(), facts.program.as_ref());
        let found = classified(&facts, DateTimeUtc::now(self.env.clock.as_ref()));
        let before = {
            let mut memory = self.memory();
            // A slow older one does not take the place of a newer.
            if memory.latest.as_ref().is_some_and(|it| it.0 > number) {
                return found;
            }
            memory.latest.replace((number, about, found.clone()))
        };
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
            Reached::Unreachable { reason, fix, .. } => {
                tracing::warn!("Other devices cannot reach this server. {reason} {fix}");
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
        let mut seen = None;
        loop {
            let now = of(&held.borrow_and_update());
            if now != seen {
                tokio::select! {
                    () = self.env.clock.sleep(SETTLES) => {}
                    Ok(()) = held.changed() => continue,
                }
                seen = now;
            } else {
                tokio::select! {
                    () = self.env.clock.sleep(EVERY) => {}
                    Ok(()) = held.changed() => continue,
                }
            }
            if seen.is_some() {
                self.check().await;
            }
        }
    }
}

fn checked(link: Option<&Link>, program: Option<&Program>) -> Checked {
    let has_tunnel = link.is_some_and(|link| link.tunnel.is_some());
    (has_tunnel, program.map(|program| program.pid))
}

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
                },
                at,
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
            let theirs: Value = serde_json::from_str(&theirs).unwrap();
            assert_eq!(ours, theirs, "{facts}");
        }
    }

    #[test]
    fn cloudflares_number_is_found_on_its_pages() {
        for (page, code) in [
            (r#"{"title":"Error 1033","error_code":1033}"#, Some(1033)),
            ("error code: 1016", Some(1016)),
            ("Error Code: 1033\n", Some(1033)),
            ("error code: 10", None),
            ("<h1>Error</h1> 1033", None),
            ("", None),
        ] {
            assert_eq!(cloudflare_error(page), code, "{page}");
        }
    }
}
