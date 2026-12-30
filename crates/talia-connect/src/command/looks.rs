//! What the running server finds when it looks whether other devices reach it, asked by the
//! commands and said in the terminal. Upstream: `checkLiveReachability` and `waitForReachability`
//! of `cli/connect.ts`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hyper::Method;
use talia_app::ServerOptions;
use talia_auth::{CommandSession, CommandSessions};
use talia_contracts::AuthEnvironmentScope as Scope;
use talia_prims::DateTimeUtc;

use super::{Around, Refused, Running, scan};
use crate::files::Link;
use crate::guide::Section;
use crate::place::Place;
use crate::reach::{Cause, RESTART, Reached};
use crate::web::{Sent, Web};

/// How long the server may look: it waits for a new name first, and then asks one thing after the
/// other.
const LOOKS: Duration = Duration::from_secs(40);
/// How long the address may take to lead here.
const REACHES: Duration = Duration::from_mins(1);
const AGAIN: Duration = Duration::from_secs(5);
/// How long a name counts as new: until then it can be unknown in one place and not in another.
const NEW: i64 = 10 * 60 * 1000;

/// A way to the server that runs, for as long as a command needs it.
struct Asks {
    web: Web,
    address: String,
    sessions: CommandSessions,
    session: CommandSession,
}

/// None where no server has run with this data.
async fn sessions(around: &Around<'_>) -> Option<CommandSessions> {
    let state_dir = &around.state_dir;
    let options = ServerOptions {
        host: None,
        port: 0,
        base_dir: state_dir.parent().unwrap_or(Path::new("/")).to_owned(),
        state_dir: state_dir.clone(),
        cwd: state_dir.clone(),
        static_dir: None,
        no_browser: true,
        auto_bootstrap_project_from_cwd: false,
    };
    let (env, random) = (around.env.clone(), Arc::clone(&around.random));
    CommandSessions::open(env, random, &options).await.ok()
}

/// The devices that this machine lets in although the account service is out, and until when each at
/// most (`talia_auth::ConnectOutage`).
pub(super) async fn let_in(around: &Around<'_>) -> Vec<(String, DateTimeUtc)> {
    let Some(sessions) = sessions(around).await else {
        return Vec::new();
    };
    sessions.without_connect().await.unwrap_or_default()
}

impl Asks {
    /// None if the server does not say where it is, or lets nobody in.
    async fn open(around: &Around<'_>, running: &Running) -> Option<Self> {
        let origin = running.origin.as_deref()?.trim_end_matches('/');
        let sessions = sessions(around).await?;
        let web = Web::new(Arc::clone(&around.env.clock)).ok()?;
        let session = sessions.client("talia connect", &[Scope::RelayRead]).await;
        Some(Self {
            web,
            address: format!("{origin}/api/connect/reachability"),
            session: session.ok()?,
            sessions,
        })
    }

    async fn look(&self) -> Option<Reached> {
        let (address, token) = (self.address.as_str(), self.session.token.as_str());
        let answer = self
            .web
            .ask(Method::POST, address, Some(token), Sent::Nothing, LOOKS);
        let answer = answer.await.ok()?;
        answer.json().filter(|_| answer.status.is_success())
    }

    /// Without it the session ends by itself a little later.
    async fn end(self) {
        let _ = self.sessions.end(self.session.id).await;
    }
}

/// Has the running server look, once. None when it does not answer.
pub(super) async fn look(around: &Around<'_>, running: &Running) -> Option<Reached> {
    let asks = Asks::open(around, running).await?;
    let found = asks.look().await;
    asks.end().await;
    found
}

/// "Tunnel connected · 4 connections · QUIC" (`formatConnectReachable`).
fn connected(connections: u32, protocol: Option<&str>) -> String {
    let s = if connections == 1 { "" } else { "s" };
    let protocol = protocol.map_or_else(String::new, |it| format!(" · {}", it.to_uppercase()));
    format!("Tunnel connected · {connections} connection{s}{protocol}")
}

/// What was found, for a person (`formatReachabilityFailure`).
pub(super) fn words(found: &Reached) -> String {
    match found {
        Reached::Reachable {
            ready_connections,
            protocol,
            ..
        } => {
            let how = connected(*ready_connections, protocol.as_deref());
            format!("✓ Other devices can reach this machine · {how}")
        }
        Reached::Unreachable {
            cause,
            reason,
            hint,
            fix,
            ..
        } => {
            let hint = hint.as_ref().map(|hint| format!("\n  {hint}"));
            let (hint, more) = (hint.unwrap_or_default(), cause.section().more());
            format!(
                "✕ Talia Connect is NOT reachable from other devices\n  {reason}{hint}\n  Fix: \
                 {fix}\n  {more}"
            )
        }
    }
}

/// What `status` adds to how the server says the link is. The server sends whoever has no tunnel
/// program to `status`, and `status` cannot.
pub(super) fn of_status(found: Option<Reached>) -> String {
    match found {
        Some(Reached::Unreachable {
            checked_at,
            cause: cause @ Cause::ConnectorNotRunning,
            reason,
            hint,
            ..
        }) => words(&Reached::Unreachable {
            checked_at,
            cause,
            reason,
            hint,
            fix: RESTART.to_owned(),
        }),
        Some(found) => words(&found),
        None => "talia did not answer, so whether other devices can reach this machine was not \
                 checked. `talia status` says how talia is."
            .to_owned(),
    }
}

/// Whether the address of `link` is one that everybody knows by `now`.
pub(super) fn is_settled(link: &Link, now: DateTimeUtc) -> bool {
    let since = link.tunnel.as_ref().map(|tunnel| tunnel.since.as_str());
    let since = since.and_then(DateTimeUtc::parse);
    !link.revoked && since.is_some_and(|since| now.millis() - since.millis() >= NEW)
}

/// Has the server look until other devices reach this machine at `host`. A `new` address that is
/// only not known yet is no failure: it needs some minutes, and nothing is to be done.
pub(super) async fn reached(
    around: &Around<'_>,
    host: &str,
    is_new: bool,
    place: &Place,
) -> Result<String, Refused> {
    let open = format!(
        "Open {} on any device and sign in with the same account.",
        place.page
    );
    let clock = &around.env.clock;
    let end = clock.monotonic() + REACHES;
    let asks = match around.running()? {
        Some(running) => Asks::open(around, &running).await,
        None => None,
    };
    let mut found = None;
    if let Some(asks) = asks {
        loop {
            found = asks.look().await.or(found);
            let is_reached = matches!(found, Some(Reached::Reachable { .. }));
            if is_reached || clock.monotonic() >= end {
                break;
            }
            clock.sleep(AGAIN).await;
        }
        asks.end().await;
    }
    match found {
        Some(Reached::Reachable { .. }) => Ok(format!(
            "✓ This machine can be reached from anywhere: https://{host}\n{open}\n{}",
            scan(&place.page, around.draws)
        )),
        Some(Reached::Unreachable { cause, reason, .. }) if is_new && cause.passes() => {
            let more = cause.section().more();
            Ok(format!(
                "The tunnel is open, but https://{host} does not lead here yet. A new address can \
                 take some minutes.\n{reason}\n`talia connect status` looks again.\n{more}\n{open}\n"
            ))
        }
        Some(found) => Err(Refused::Failed(words(&found))),
        None => Err(Refused::Failed(format!(
            "✕ Could not check Talia Connect\n  The talia that runs on this machine did not \
             answer.\n  Fix: run `talia status`, then `talia connect status`.\n  {}",
            Section::Stages.more()
        ))),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    /// Upstream's own words for each thing that a look can find, but for the link of the guide,
    /// which `guide.rs` compares.
    #[test]
    fn a_look_is_said_as_upstream_says_it() {
        let recorded = include_str!("../../tests/upstream/expected/routes.json");
        let recorded: Value = serde_json::from_str(recorded).unwrap();
        let found = recorded["reachability"]["found"].as_array().unwrap();
        assert_eq!(found.len(), 86);
        for one in found {
            let result: Reached = serde_json::from_value(one["result"].clone()).unwrap();
            let theirs = one["said"].as_str().unwrap();
            let theirs = theirs.replace("✕ T3 Connect", "✕ Talia Connect");
            let ours = words(&result);
            let lines = |said: &str| -> Vec<String> {
                let lines = said.lines().map(|line| {
                    let more = line.split_once("More info: ");
                    more.map_or_else(|| line.to_owned(), |(before, _)| before.to_owned())
                });
                lines.collect()
            };
            assert_eq!(lines(&ours), lines(&theirs), "{}", one["facts"]);
        }
    }

    #[test]
    fn one_connection_is_not_several() {
        assert_eq!(
            connected(1, Some("http2")),
            "Tunnel connected · 1 connection · HTTP2"
        );
        assert_eq!(connected(4, None), "Tunnel connected · 4 connections");
    }
}
