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
use crate::parse::{self, Holder, Status, Target};
use crate::serve::Publication;

/// Between two tries where Tailscale does not answer, as at the start of the
/// machine.
const AGAIN: Duration = Duration::from_secs(30);

/// Why a route that is noted cannot be taken down now, for the app's row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Stands {
    /// Tailscale keeps its routes for each network that it signs in to, and is on
    /// another one.
    OtherNetwork,
    /// Another program has the port it leads to, and may have published it anew.
    OtherProgram,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Note {
    host: String,
    local_port: u16,
    serve_port: u16,
    /// The machine's name without its first part, which can change. None where
    /// it was not known: taken for the network of now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tailnet: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stands: Option<Stands>,
}

impl Note {
    fn of(publication: &Publication, tailnet: Option<&str>) -> Self {
        let Target { host, port } = publication.target();
        Self {
            host,
            local_port: port,
            serve_port: publication.serve_port,
            tailnet: tailnet.map(str::to_owned),
            stands: None,
        }
    }

    fn is_at_the_place_of(&self, publication: &Publication) -> bool {
        let Target { host, port } = publication.target();
        (&self.host, self.local_port, self.serve_port) == (&host, port, publication.serve_port)
    }

    /// Whether it is of the network that Tailscale is on. None when that is not
    /// known.
    fn is_of(&self, tailnet: Option<&str>) -> Option<bool> {
        match (self.tailnet.as_deref(), tailnet) {
            (None, _) => Some(true),
            (Some(noted), Some(now)) => Some(noted == now),
            (Some(_), None) => None,
        }
    }

    fn keep(&self, at: &Path) -> io::Result<()> {
        let text = talia_json::to_string(self).map_err(io::Error::other)?;
        // Whole or not at all: half of it would be no note.
        let beside = at.with_extension("json.new");
        std::fs::write(&beside, text)?;
        std::fs::rename(&beside, at)
    }

    /// Notes why the route stands, and logs it once.
    fn stands(&self, at: &Path, why: Option<Stands>) {
        if self.stands == why {
            return;
        }
        let (serve_port, local_port) = (self.serve_port, self.local_port);
        match why {
            Some(Stands::OtherNetwork) => tracing::warn!(
                serve_port,
                "a Tailscale Serve route of talia is still set in another network than the one \
                 Tailscale is on now; it can only be taken down there, and nothing is published \
                 until then"
            ),
            Some(Stands::OtherProgram) => tracing::warn!(
                serve_port,
                local_port,
                "Tailscale Serve left on; the route is of an earlier run, but another program has \
                 its port now. `tailscale serve --https={serve_port} --set-path=/ off` removes it"
            ),
            None => {}
        }
        let note = Self {
            stands: why,
            ..self.clone()
        };
        if let Err(error) = note.keep(at) {
            tracing::warn!(%error, "could not note why the Tailscale Serve route stands");
        }
    }
}

/// The network of a machine with this name.
pub(crate) fn tailnet_of(status: &Status) -> Option<String> {
    let name = status.magic_dns_name.as_ref()?;
    name.split_once('.')
        .map(|(_, tailnet)| tailnet.to_lowercase())
}

/// Notes a route that is about to be set. `false` when it may not be: the note
/// has room for one, and names a route in another network, or it is not known
/// which one Tailscale is on.
pub(crate) fn write(publication: &Publication, tailnet: Option<&str>) -> io::Result<bool> {
    let at = &publication.note;
    let next = Note::of(publication, tailnet);
    if let Some(left) = read(at)?.filter(|left| left.is_at_the_place_of(publication)) {
        match left.is_of(tailnet) {
            Some(true) if left == next => return Ok(true),
            Some(true) => {}
            Some(false) => {
                left.stands(at, Some(Stands::OtherNetwork));
                return Ok(false);
            }
            None => return Ok(false),
        }
    }
    next.keep(at).map(|()| true)
}

/// Whether the note is of this route, its network is known, and nothing was in
/// the way of it.
pub(crate) fn is_settled(publication: &Publication) -> bool {
    read(&publication.note).ok().flatten().is_some_and(|note| {
        note.is_at_the_place_of(publication) && note.tailnet.is_some() && note.stands.is_none()
    })
}

/// None where there is none, or something else.
fn read(note: &Path) -> io::Result<Option<Note>> {
    match std::fs::read_to_string(note) {
        Ok(text) => Ok(talia_json::from_str(&text).ok()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Forgets the route of `publication` in the network `tailnet`, and no other that
/// the note may name.
pub(crate) fn forget_own(publication: &Publication, tailnet: Option<&str>) {
    let note = read(&publication.note).ok().flatten();
    if note.is_some_and(|note| {
        note.is_at_the_place_of(publication) && note.is_of(tailnet) == Some(true)
    }) {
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

/// What Tailscale says of a route now.
pub(crate) struct Found {
    /// Whether the root route of the port surely leads to the target alone. None
    /// when that cannot be told now: until Tailscale has connected, its program
    /// says without an error that there are no routes, and they come back.
    pub ours: Option<bool>,
    /// The network it is on.
    pub tailnet: Option<String>,
}

pub(crate) async fn find(tailscale: &Tailscale, serve_port: u16, target: &Target) -> Found {
    // In this order: routes that were read before it had connected would be taken
    // for those of afterwards.
    let status = tailscale.status().await;
    let routes = tailscale.serve_status().await;
    Found {
        ours: routes
            .ok()
            .and_then(|routes| is_ours(&routes, status.as_ref().ok(), serve_port, target)),
        tailnet: status.as_ref().ok().and_then(tailnet_of),
    }
}

fn is_ours(
    routes: &str,
    status: Option<&Status>,
    serve_port: u16,
    target: &Target,
) -> Option<bool> {
    // The name is not to be had. Whichever it is, what is turned off is ours if no
    // root of the port is anybody else's.
    let Some(status) = status else {
        return only_ours(routes, serve_port, target);
    };
    if status.running != Some(true) {
        return None;
    }
    let name = status.magic_dns_name.as_deref()?;
    let leading_here = parse::routes_to(routes, target)?;
    Some(leading_here.iter().any(|route| {
        let host = route.host.as_deref();
        route.serve_port == i64::from(serve_port)
            && route.mount.as_deref() == Some("/")
            && route.owner.is_none()
            && route.ambiguous.is_none()
            && host.is_some_and(|host| host.to_lowercase() == name.to_lowercase())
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
/// `own_port` is the one this server listens on. `false` when it stands and is to
/// be tried again: Tailscale did not answer, is not connected or is on another
/// network, or another program has the port the route leads to.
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
    // In which network that is counts when it is about to be set ([`write`]).
    if next.is_some_and(|next| left.is_at_the_place_of(next)) {
        return true;
    }
    let (local_port, serve_port) = (left.local_port, left.serve_port);
    let target = Target {
        host: left.host.clone(),
        port: local_port,
    };
    let found = find(tailscale, serve_port, &target).await;
    match left.is_of(found.tailnet.as_deref()) {
        None => return false,
        Some(false) => {
            left.stands(note, Some(Stands::OtherNetwork));
            return false;
        }
        Some(true) => {}
    }
    match found.ours {
        None => return false,
        Some(false) => {
            forget(note);
            return true;
        }
        // Whoever has the port now may have published it anew: the same route.
        Some(true)
            if local_port != own_port && tailscale.listens(&target.host, local_port).await =>
        {
            left.stands(note, Some(Stands::OtherProgram));
            return false;
        }
        Some(true) => left.stands(note, None),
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
