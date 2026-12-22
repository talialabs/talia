//! Whether a request came over a route that can carry a large body
//! (`isDirectRouteRequest` and `isTailscalePeerRequest`,
//! `apps/server/src/auth/utils.ts`; the address ranges are
//! `packages/shared/src/hostClassification.ts`).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use axum::http::HeaderMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Route {
    /// Through a relay or a tunnel, or nobody can say. They have body limits of
    /// their own.
    #[default]
    Relayed,
    Direct,
    /// Direct, and the peer itself has a Tailscale address.
    TailscalePeer,
}

/// The route of a request with these `headers` from `peer`, the other end of
/// its connection.
#[must_use]
pub fn route_of(headers: &HeaderMap, peer: Option<IpAddr>) -> Route {
    let Some(peer) = peer.map(unmapped) else {
        return Route::Relayed;
    };
    // Cloudflare tunnels can look like loopback even with no forwarded address.
    if headers.contains_key("cf-ray") {
        return Route::Relayed;
    }
    // A loopback peer is a proxy on this machine (Tailscale Serve); only the
    // entry it appended is believed.
    let client = match peer.is_loopback() {
        false => peer,
        true => forwarded_by(headers).unwrap_or(peer),
    };
    let forwarded = headers.contains_key("x-forwarded-for") || headers.contains_key("forwarded");
    // A proxy can carry public traffic even on loopback. Tailscale Serve
    // forwards a tailnet address.
    let direct = match forwarded {
        true => is_tailnet(client) || is_shared(client),
        false => is_private(client),
    };
    match direct {
        false => Route::Relayed,
        true if !forwarded && (is_tailnet(peer) || is_shared(peer)) => Route::TailscalePeer,
        true => Route::Direct,
    }
}

/// The last entry of `X-Forwarded-For`, when it is an address.
fn forwarded_by(headers: &HeaderMap) -> Option<IpAddr> {
    let value = headers.get_all("x-forwarded-for").iter().next_back()?;
    let last = value.to_str().ok()?.rsplit(',').next()?.trim();
    let last = last.strip_prefix("::ffff:").unwrap_or(last);
    // Node takes an IPv6 address with a zone.
    let bare = match last.split_once('%') {
        Some((address, zone)) if !zone.is_empty() && address.contains(':') => address,
        _ => last,
    };
    bare.parse().ok()
}

fn unmapped(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(address, IpAddr::V4),
        IpAddr::V4(_) => address,
    }
}

fn is_tailnet(address: IpAddr) -> bool {
    matches!(address, IpAddr::V6(v6) if v6.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0])
}

/// 100.64.0.0/10.
fn is_shared(address: IpAddr) -> bool {
    matches!(address, IpAddr::V4(v4) if v4.octets()[0] == 100 && (64..128).contains(&v4.octets()[1]))
}

fn is_private(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => is_private_v4(v4),
        IpAddr::V6(v6) => is_private_v6(v6),
    }
}

fn is_private_v4(address: Ipv4Addr) -> bool {
    let [a, b, ..] = address.octets();
    matches!(a, 0 | 10 | 127)
        || is_shared(IpAddr::V4(address))
        || (a == 172 && (16..32).contains(&b))
        || (a == 192 && b == 168)
        || (a == 169 && b == 254)
        || (a == 198 && (18..20).contains(&b))
}

fn is_private_v6(address: Ipv6Addr) -> bool {
    let first = address.segments()[0];
    address.is_loopback()
        || address.is_unspecified()
        || first & 0xfe00 == 0xfc00
        || first & 0xffc0 == 0xfe80
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `tests/upstream/route.mjs` writes what upstream says of these.
    #[test]
    fn a_route_is_told_as_upstream_tells_it() {
        let cases: serde_json::Value =
            serde_json::from_str(include_str!("../tests/upstream/route.json")).unwrap();
        let cases = cases.as_array().unwrap();
        assert!(cases.len() > 100);
        for case in cases {
            let mut headers = HeaderMap::new();
            for (name, value) in case["headers"].as_object().unwrap() {
                headers.insert(
                    axum::http::HeaderName::try_from(name).unwrap(),
                    value.as_str().unwrap().parse().unwrap(),
                );
            }
            let peer = case["peer"].as_str().map(|peer| peer.parse().unwrap());
            let expected = match (
                case["direct"].as_bool().unwrap(),
                case["tailscalePeer"].as_bool().unwrap(),
            ) {
                (false, _) => Route::Relayed,
                (true, false) => Route::Direct,
                (true, true) => Route::TailscalePeer,
            };
            assert_eq!(route_of(&headers, peer), expected, "{case}");
        }
    }
}
