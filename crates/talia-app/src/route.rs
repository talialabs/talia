//! Whether a request reaches this server with nothing in between that limits
//! how much it may carry (`isDirectRouteRequest`, `auth/utils.ts`): a relay or
//! tunnel has its own limit on a body.
//!
//! It only widens what an upload may hold. It opens nothing: the upload is
//! signed for the client that asked, and the disk is checked on the way.

use std::net::{IpAddr, SocketAddr};

use axum::extract::ConnectInfo;
use axum::http::request::Parts;

fn header<'a>(parts: &'a Parts, name: &str) -> Option<&'a str> {
    parts
        .headers
        .get(name)
        .and_then(|value| value.to_str().ok())
}

/// The address the request came from. A loopback peer is a proxy on this
/// machine, and only the entry it added to `X-Forwarded-For`, the last, is
/// believed.
fn address(parts: &Parts) -> Option<IpAddr> {
    let peer = parts.extensions.get::<ConnectInfo<SocketAddr>>()?.0.ip();
    let peer = peer.to_canonical();
    if !peer.is_loopback() {
        return Some(peer);
    }
    let forwarded = header(parts, "x-forwarded-for")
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
    if parts.headers.contains_key("x-forwarded-for") || parts.headers.contains_key("forwarded") {
        return is_tailnet(address) || is_shared(address);
    }
    is_private(address)
}
