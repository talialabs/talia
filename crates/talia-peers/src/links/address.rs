//! Which addresses may be sent a pairing code or a token.
//! Upstream: `peerOrigin`, `packages/shared/src/hostClassification.ts`.

use std::net::Ipv6Addr;

use url::Url;

use super::failure::{Failure, Reason};

fn normalized(host: &str) -> String {
    let host = host.to_lowercase();
    let host = host.strip_prefix('[').unwrap_or(&host);
    let host = host.strip_suffix(']').unwrap_or(host);
    host.trim_end_matches('.').to_owned()
}

/// `isLocalLoopbackHost`. A parsed address has its numbers written out, so
/// `127.1` arrives here as `127.0.0.1`.
pub(crate) fn is_loopback(host: &str) -> bool {
    let host = normalized(host);
    let v4 = host.parse::<std::net::Ipv4Addr>();
    host == "localhost" || host == "::1" || v4.is_ok_and(|address| address.is_loopback())
}

/// `isTailnetHost`: a MagicDNS name or `fd7a:115c:a1e0::/48`. An address in
/// 100.64.0.0/10 alone does not say that Tailscale carries it.
fn is_tailnet(host: &str) -> bool {
    let host = normalized(host);
    host.ends_with(".ts.net")
        || host
            .parse::<Ipv6Addr>()
            .is_ok_and(|address| address.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0])
}

pub(crate) fn host_of(origin: &str) -> String {
    let url = Url::parse(origin).ok();
    url.and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_default()
}

/// The origin another environment is reached at. Plain http is taken only
/// where the network already encrypts.
pub(crate) fn origin(address: &str) -> Result<String, Failure> {
    let parsed = Url::parse(address)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"));
    let Some(url) = parsed else {
        // Never the address as given: it may hold a password.
        return Err(Failure::new(
            Reason::Unreachable,
            "That address is not an http or https address.",
        ));
    };
    let origin = url.origin().ascii_serialization();
    let host = url.host_str().unwrap_or_default();
    if url.scheme() == "http" && !is_loopback(host) && !is_tailnet(host) {
        return Err(Failure::new(
            Reason::Unreachable,
            format!(
                "{origin} is plain http, which would send the link's credentials unencrypted. \
                 Use its https address, or its Tailscale address."
            ),
        ));
    }
    Ok(origin)
}
