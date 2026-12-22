//! Whether a request reaches this server with nothing in between that limits
//! how much it may carry (`isDirectRouteRequest`, `auth/utils.ts`): a relay or
//! tunnel has its own limit on a body.
//!
//! It only widens what an upload may hold. It opens nothing: the upload is
//! signed for the client that asked, and the disk is checked on the way.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::extract::ConnectInfo;
use axum::http::request::Parts;

/// The time the body of a request may take to arrive, as a switch: the server
/// puts one on each request that has a body and times it, and an upload taken
/// as large turns it off (`allowLongUpload`).
#[derive(Clone, Debug, Default)]
pub struct BodyDeadline(Arc<AtomicBool>);

impl BodyDeadline {
    pub fn lift(&self) {
        self.0.store(true, Ordering::Release);
    }

    #[must_use]
    pub fn lifted(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// The socket's own address, whatever a proxy says of it.
fn peer(parts: &Parts) -> Option<IpAddr> {
    let peer = parts.extensions.get::<ConnectInfo<SocketAddr>>()?.0.ip();
    Some(peer.to_canonical())
}

/// The address the request came from. A loopback peer is a proxy on this
/// machine, and only the entry it added to `X-Forwarded-For`, the last, is
/// believed.
fn address(parts: &Parts) -> Option<IpAddr> {
    let peer = peer(parts)?;
    if !peer.is_loopback() {
        return Some(peer);
    }
    // Lines of one header read as one list, so the last line has the last entry.
    let forwarded = parts
        .headers
        .get_all("x-forwarded-for")
        .iter()
        .next_back()
        .and_then(|value| value.to_str().ok())
        .and_then(|list| list.rsplit(',').next())
        .and_then(|last| last.trim().parse::<IpAddr>().ok())
        .map(|ip| ip.to_canonical());
    Some(forwarded.unwrap_or(peer))
}

/// Tailscale's range, which carriers share.
fn is_shared(address: IpAddr) -> bool {
    matches!(address, IpAddr::V4(v4) if matches!(v4.octets(), [100, 64..=127, ..]))
}

fn is_tailnet(address: IpAddr) -> bool {
    matches!(address, IpAddr::V6(v6) if v6.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0])
}

/// `isPrivateNetworkHost`, of an address.
fn is_private(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => {
            let [first, second, ..] = v4.octets();
            match first {
                0 | 10 | 127 => true,
                100 => (64..=127).contains(&second),
                172 => (16..=31).contains(&second),
                192 => second == 168,
                169 => second == 254,
                198 => (18..=19).contains(&second),
                _ => false,
            }
        }
        IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            v6.is_loopback()
                || v6.is_unspecified()
                || first & 0xfe00 == 0xfc00
                || first & 0xffc0 == 0xfe80
        }
    }
}

fn is_forwarded(parts: &Parts) -> bool {
    parts.headers.contains_key("x-forwarded-for") || parts.headers.contains_key("forwarded")
}

/// Whether the peer itself has a Tailscale address and nothing forwarded the
/// request (`isTailscalePeerRequest`): the client is then on a direct route of
/// the tailnet, whatever host name it dialed.
#[must_use]
pub fn is_tailscale_peer(parts: &Parts) -> bool {
    peer(parts).is_some_and(|peer| is_tailnet(peer) || is_shared(peer)) && !is_forwarded(parts)
}

/// Whether the request came over a route of the local machine, network or
/// tailnet, not through a relay or a public proxy.
#[must_use]
pub fn is_direct_route(parts: &Parts) -> bool {
    // A Cloudflare tunnel can look like loopback even with no forwarded address.
    if parts.headers.contains_key("cf-ray") {
        return false;
    }
    let Some(address) = address(parts) else {
        return false;
    };
    // A proxy can carry public traffic even on loopback. Tailscale Serve
    // forwards a tailnet address.
    if is_forwarded(parts) {
        return is_tailnet(address) || is_shared(address);
    }
    is_private(address)
}
