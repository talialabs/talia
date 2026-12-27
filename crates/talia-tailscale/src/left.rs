//! A route that a server left behind which did not end in order. talia's own:
//! upstream leaves it, and it then leads to whatever takes the port.
//!
//! The server notes its route before it sets it, and forgets the note once the
//! route is down. A note that is still there at the next start is of a server
//! that was killed, or whose `tailscale` did not answer on the way out.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::Tailscale;
use crate::parse::{self, Holder, Target};
use crate::serve::Publication;

/// Between two tries where Tailscale does not answer, as at the start of the
/// machine.
const AGAIN: Duration = Duration::from_secs(30);

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Note {
    host: String,
    local_port: u16,
    serve_port: u16,
}

impl Note {
    fn of(publication: &Publication) -> Self {
        let Target { host, port } = publication.target();
        Self {
            host,
            local_port: port,
            serve_port: publication.serve_port,
        }
    }
}

pub(crate) fn write(publication: &Publication) -> io::Result<()> {
    let note = Note::of(publication);
    if read(&publication.note)?.as_ref() == Some(&note) {
        return Ok(());
    }
    let text = talia_json::to_string(&note).map_err(io::Error::other)?;
    // Whole or not at all: half of it would be no note.
    let beside = publication.note.with_extension("json.new");
    std::fs::write(&beside, text)?;
    std::fs::rename(&beside, &publication.note)
}

/// None where there is none, or something else.
fn read(note: &Path) -> io::Result<Option<Note>> {
    match std::fs::read_to_string(note) {
        Ok(text) => Ok(talia_json::from_str(&text).ok()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Forgets the route of `publication`, and no other that the note may name.
pub(crate) fn forget_own(publication: &Publication) {
    if read(&publication.note).is_ok_and(|note| note == Some(Note::of(publication))) {
        forget(&publication.note);
    }
}

fn forget(note: &Path) {
    if let Err(error) = std::fs::remove_file(note)
        && error.kind() != io::ErrorKind::NotFound
    {
        tracing::warn!(%error, "could not forget the Tailscale Serve route");
    }
}

/// Whether the root route of `serve_port` surely leads to `target` alone. None
/// when that cannot be told now: until Tailscale has connected, its program says
/// without an error that there are no routes, and they come back.
pub(crate) async fn is_ours(
    tailscale: &Tailscale,
    serve_port: u16,
    target: &Target,
) -> Option<bool> {
    let (routes, status) = tokio::join!(tailscale.serve_status(), tailscale.status());
    let routes = routes.ok()?;
    // The name is not to be had. Whichever it is, what is turned off is ours if no
    // root of the port is anybody else's.
    let Ok(status) = status else {
        return only_ours(&routes, serve_port, target);
    };
    if status.running != Some(true) {
        return None;
    }
    let name = status.magic_dns_name?.to_lowercase();
    let leading_here = parse::routes_to(&routes, target)?;
    Some(leading_here.iter().any(|route| {
        route.serve_port == i64::from(serve_port)
            && route.mount.as_deref() == Some("/")
            && route.owner.is_none()
            && route.ambiguous.is_none()
            && route.host.as_ref().map(|host| host.to_lowercase()) == Some(name.clone())
    }))
}

/// The same without the machine's name: only where every handler at the root of
/// `serve_port` is this server's, or none is.
fn only_ours(routes: &str, serve_port: u16, target: &Target) -> Option<bool> {
    let holders = parse::root_holders(routes, serve_port, target)?;
    let leading_here = parse::routes_to(routes, target)?;
    let unsure = leading_here
        .iter()
        .any(|route| route.serve_port == i64::from(serve_port) && route.ambiguous.is_some());
    let ours = holders.iter().filter(|holder| **holder == Holder::Ours);
    match ours.count() {
        _ if unsure || holders.is_empty() => None,
        0 => Some(false),
        count if count == holders.len() => Some(true),
        _ => None,
    }
}

/// Takes down the route that `note` names, unless `next`, which is about to be
/// published, is the same one. Only one that is surely this talia's goes: it
/// leads where the note says, and nobody else has taken that port since.
///
/// `own_port` is the one this server listens on. `false` when Tailscale did not
/// answer or is not connected: then it is to be tried again.
pub async fn clear(
    tailscale: &Tailscale,
    note: &Path,
    own_port: u16,
    next: Option<&Publication>,
) -> bool {
    let left = match read(note) {
        Ok(Some(left)) => left,
        Ok(None) => return true,
        Err(error) => {
            tracing::warn!(%error, "could not read the note of the Tailscale Serve route");
            return true;
        }
    };
    if next.is_some_and(|next| Note::of(next) == left) {
        return true;
    }
    let Note {
        host,
        local_port,
        serve_port,
    } = left;
    let target = Target {
        host,
        port: local_port,
    };
    match is_ours(tailscale, serve_port, &target).await {
        None => return false,
        Some(false) => {
            forget(note);
            return true;
        }
        // Whoever has the port now may have published it anew: the same route.
        Some(true)
            if local_port != own_port && tailscale.listens(&target.host, local_port).await =>
        {
            tracing::warn!(
                serve_port,
                local_port,
                "Tailscale Serve left on; the route is of an earlier run, but another program has \
                 its port now. `tailscale serve --https={serve_port} --set-path=/ off` removes it"
            );
            return true;
        }
        Some(true) => {}
    }
    match tailscale.disable_serve(serve_port).await {
        Ok(()) => {
            forget(note);
            tracing::info!(
                serve_port,
                "took down the Tailscale Serve route that an earlier run left"
            );
            true
        }
        Err(error) => {
            tracing::warn!(
                serve_port,
                %error,
                "could not take down the Tailscale Serve route that an earlier run left"
            );
            false
        }
    }
}

/// [`clear`] for a server that publishes nothing, until it is done or `stop`.
pub async fn clear_until(
    tailscale: Tailscale,
    note: PathBuf,
    own_port: u16,
    stop: CancellationToken,
) {
    while !clear(&tailscale, &note, own_port, None).await {
        tokio::select! {
            () = stop.cancelled() => return,
            () = tailscale.clock.sleep(AGAIN) => {}
        }
    }
}
