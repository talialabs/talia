//! The address an action serves at: what of it can be opened (`normalizePreviewUrl`), which port a
//! server of it listens on, and the address the system's browser reaches it at
//! (`browserTargetResolver.ts`).

use std::net::{Ipv4Addr, Ipv6Addr};

use url::Url;

/// The schemes that are refused before anything is completed.
const NOT_WEB: [&str; 14] = [
    "about",
    "blob",
    "chrome",
    "data",
    "file",
    "ftp",
    "javascript",
    "mailto",
    "sms",
    "ssh",
    "tel",
    "view-source",
    "ws",
    "wss",
];

/// Why an address is not opened, in the web app's words.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    #[error(
        "Invalid preview URL (empty). Use an http(s) URL or a schemeless host such as localhost:5173."
    )]
    Empty,
    #[error(
        "Invalid preview URL (parse). Use an http(s) URL or a schemeless host such as localhost:5173."
    )]
    Parse,
    #[error(
        "Invalid preview URL (unsupported-protocol). Use an http(s) URL or a schemeless host such as localhost:5173."
    )]
    Scheme,
}

/// What stands before the first colon, when it can name a scheme.
fn scheme(address: &str) -> Option<String> {
    let (scheme, _) = address.split_once(':')?;
    let mut signs = scheme.chars();
    let first = signs.next()?.is_ascii_alphabetic();
    let rest = signs.all(|sign| sign.is_ascii_alphanumeric() || "+.-".contains(sign));
    (first && rest).then(|| scheme.to_ascii_lowercase())
}

/// The address that is opened for what was written: always `http` or `https`.
pub fn normalize(written: &str) -> Result<String, Refused> {
    let address = written.trim();
    if address.is_empty() {
        return Err(Refused::Empty);
    }
    let named = scheme(address);
    let named = named.as_deref();
    if named.is_some_and(|scheme| NOT_WEB.contains(&scheme)) {
        return Err(Refused::Scheme);
    }
    let lower = address.to_ascii_lowercase();
    let local = ["localhost", "127.0.0.1", "0.0.0.0", "[::1]", "[::]"]
        .iter()
        .any(|host| {
            lower
                .strip_prefix(host)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with([':', '/']))
        });
    // A host and its port, which reads as a scheme but is none.
    let host_and_port = address.split_once(':').is_some_and(|(host, rest)| {
        let port = rest.split(['/', '?', '#']).next().unwrap_or_default();
        !host.is_empty()
            && !host.contains(['/', '?', '#', '@'])
            && !port.is_empty()
            && port.bytes().all(|byte| byte.is_ascii_digit())
    });
    let web = matches!(named, Some("http" | "https"));
    let after = address.split_once(':').map_or("", |(_, after)| after);
    // It says itself how it is reached.
    let complete = (named.is_some() && after.starts_with("//"))
        || lower.starts_with("http:/")
        || lower.starts_with("https:/")
        || (web && !host_and_port);
    let candidate = if complete {
        address.to_owned()
    } else {
        let protocol = if local { "http" } else { "https" };
        format!("{protocol}://{address}")
    };
    let url = Url::parse(&candidate).map_err(|_| Refused::Parse)?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(Refused::Scheme);
    }
    let host = url.host_str().unwrap_or_default();
    let loopback = is_loopback(host) || is_wildcard(host) || bare(host).ends_with(".localhost");
    if !complete && !local && loopback {
        let url = Url::parse(&format!("http://{address}")).map_err(|_| Refused::Parse)?;
        return Ok(url.into());
    }
    Ok(url.into())
}

/// The port that a server of this address listens on, where the address is of this kind of host.
/// Such a server can be stopped from the action's row.
#[must_use]
pub fn server_port(written: &str) -> Option<u16> {
    let url = Url::parse(written).ok()?;
    let host = url.host_str()?;
    ["localhost", "127.0.0.1", "[::1]"]
        .contains(&host)
        .then(|| url.port_or_known_default())
        .flatten()
}

/// A host in small letters, without brackets and trailing dots.
fn bare(host: &str) -> String {
    let host = host.to_ascii_lowercase();
    let host = host.strip_prefix('[').unwrap_or(&host);
    let host = host.strip_suffix(']').unwrap_or(host);
    host.trim_end_matches('.').to_owned()
}

fn is_loopback(host: &str) -> bool {
    let host = bare(host);
    host == "localhost"
        || host == "::1"
        || host
            .parse::<Ipv4Addr>()
            .is_ok_and(|ip| ip.octets()[0] == 127)
}

fn is_wildcard(host: &str) -> bool {
    matches!(host, "0.0.0.0" | "::" | "[::]")
}

/// A host that is reached directly, not over the open internet (`isPrivateNetworkHost`).
#[must_use]
pub fn is_private(host: &str) -> bool {
    let host = bare(host);
    if host == "::"
        || is_loopback(&host)
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host == "home.arpa"
        || host.ends_with(".home.arpa")
        || !host.contains(['.', ':'])
        || host.ends_with(".ts.net")
    {
        return true;
    }
    let ipv4 = host.parse::<Ipv4Addr>().ok().or_else(|| {
        let ipv6 = host.parse::<Ipv6Addr>().ok()?;
        ipv6.to_ipv4_mapped()
    });
    if let Some(ip) = ipv4 {
        let [first, second, ..] = ip.octets();
        return matches!(first, 0 | 10 | 127)
            || (first == 100 && (64..=127).contains(&second))
            || (first == 172 && (16..=31).contains(&second))
            || (first == 192 && second == 168)
            || (first == 169 && second == 254)
            || (first == 198 && (18..=19).contains(&second));
    }
    let Ok(ipv6) = host.parse::<Ipv6Addr>() else {
        return false;
    };
    let first = ipv6.segments()[0];
    (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
}

/// Where the system's browser of this machine reaches `url`, a [`normalize`]d address, when the
/// server is at `origin`. A loopback address is the server's machine: it is reached by that
/// machine's name where that is on the private network, and otherwise not at all.
#[must_use]
pub fn outside(url: &str, origin: &str) -> Option<String> {
    let mut address = Url::parse(url).ok()?;
    let host = address.host_str()?;
    let here = ["localhost", "127.0.0.1", "0.0.0.0", "[::1]", "[::]"];
    if !here.contains(&host) {
        return Some(url.to_owned());
    }
    let server = Url::parse(origin).ok()?;
    let server = server.host_str()?;
    if is_loopback(server) {
        return Some(url.to_owned());
    }
    if !is_private(server) {
        return None;
    }
    address.set_host(Some(server)).ok()?;
    Some(address.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_server_on_this_kind_of_host_is_matched_to_a_row() {
        assert_eq!(server_port("http://localhost:5173/app"), Some(5173));
        assert_eq!(server_port("https://127.0.0.1"), Some(443));
        assert_eq!(server_port("http://[::1]"), Some(80));
        for other in [
            "localhost:5173",
            "http://0.0.0.0:1",
            "http://example.com:1",
            "",
        ] {
            assert_eq!(server_port(other), None, "{other}");
        }
    }

    #[test]
    fn the_systems_browser_reaches_the_servers_loopback_by_the_servers_name() {
        let url = "http://localhost:5173/a?b";
        for here in ["http://127.0.0.1:3773", "http://localhost:3773"] {
            assert_eq!(outside(url, here).as_deref(), Some(url));
        }
        assert_eq!(
            outside(url, "http://100.64.0.7:3773").as_deref(),
            Some("http://100.64.0.7:5173/a?b")
        );
        assert_eq!(
            outside(url, "https://box.tail.ts.net").as_deref(),
            Some("http://box.tail.ts.net:5173/a?b")
        );
        assert_eq!(outside(url, "https://example.com"), None);
        let far = "https://example.com/";
        assert_eq!(outside(far, "https://example.org").as_deref(), Some(far));
    }
}
