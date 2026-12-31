//! What a request says about itself: headers as Node hands them over, cookies,
//! the credential, the origin and the client. Upstream: `auth/utils.ts`,
//! `EnvironmentAuth.ts` 745-880.

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use axum::extract::{ConnectInfo, OriginalUri};
use axum::http::request::Parts;
use sha2::{Digest, Sha256};
use talia_app::{DevWeb, ServerOptions, ViaHome};
use talia_prims::js;
use url::Url;

use crate::feature::Setup;
use crate::rows::{Client, DeviceType};

const COOKIE: &str = "t3_session";

/// Pages of the desktop app, which are served from its own scheme.
const TRUSTED_ORIGINS: [&str; 2] = ["t3code://app", "t3code-dev://app"];

/// A header as upstream sees it: bytes as Latin-1, and a repeated one joined,
/// or its first value where Node ignores repetitions.
pub(crate) fn header(parts: &Parts, name: &str) -> Option<String> {
    let mut values = parts.headers.get_all(name).iter().map(|value| {
        value
            .as_bytes()
            .iter()
            .map(|byte| char::from(*byte))
            .collect::<String>()
    });
    let first = values.next()?;
    let separator = match name {
        "authorization" | "content-type" | "host" | "user-agent" => return Some(first),
        "cookie" => "; ",
        _ => ", ",
    };
    Some(values.fold(first, |joined, value| joined + separator + &value))
}

/// A cookie's value (Effect's `Cookies.parseHeader`): the first of a name.
fn cookie(parts: &Parts, wanted: &str) -> Option<String> {
    let header = header(parts, "cookie")?;
    let (_, value) = header
        .split(';')
        .filter_map(|pair| pair.split_once('='))
        .find(|(name, _)| js::trim(name) == wanted)?;
    let value = js::trim(value);
    let value = match value.strip_prefix('"') {
        Some(quoted) => {
            let mut inner = quoted.chars();
            inner.next_back();
            js::trim(inner.as_str())
        }
        None => value,
    };
    Some(js::decode_uri_component(value).unwrap_or_else(|_| value.to_owned()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Cookie,
    /// The name used before servers reachable from elsewhere had their own.
    LegacyCookie,
    Bearer,
    Dpop,
}

impl Source {
    /// Sent by the browser on its own, so the page that asked matters.
    pub(crate) fn is_cookie(self) -> bool {
        matches!(self, Self::Cookie | Self::LegacyCookie)
    }
}

pub(crate) struct Credential {
    pub token: String,
    pub source: Source,
}

fn authorization(parts: &Parts, scheme: &str) -> Option<String> {
    let header = header(parts, "authorization")?;
    let (found, rest) = header.split_once(' ')?;
    let token = js::trim(rest);
    (found.eq_ignore_ascii_case(scheme) && !token.is_empty()).then(|| token.to_owned())
}

pub(crate) fn credential(parts: &Parts, cookies: &CookieNames) -> Option<Credential> {
    let found = |token, source| Some(Credential { token, source });
    if let Some(token) = cookie(parts, &cookies.name).filter(|token| !token.is_empty()) {
        return found(token, Source::Cookie);
    }
    if let Some(token) = authorization(parts, "bearer") {
        return found(token, Source::Bearer);
    }
    if let Some(token) = authorization(parts, "dpop") {
        return found(token, Source::Dpop);
    }
    found(
        cookie(parts, cookies.legacy.as_deref()?)?,
        Source::LegacyCookie,
    )
}

/// Whether it came to the port that is open at home for the devices of the account.
pub(crate) fn via_home(parts: &Parts) -> bool {
    parts.extensions.get::<ViaHome>().is_some()
}

/// The token of an `Authorization: Bearer` header.
pub(crate) fn bearer(parts: &Parts) -> Option<String> {
    authorization(parts, "bearer")
}

/// The token of an `Authorization: DPoP` header, used or not.
pub(crate) fn dpop_token(parts: &Parts) -> Option<String> {
    authorization(parts, "dpop")
}

/// Whether the request uses the `DPoP` scheme, to answer a refusal in it.
pub(crate) fn asks_with_dpop(parts: &Parts) -> bool {
    header(parts, "authorization").is_some_and(|value| {
        value
            .get(..5)
            .is_some_and(|start| start.eq_ignore_ascii_case("dpop "))
    })
}

fn first_value(value: Option<String>) -> Option<String> {
    let value = value?;
    let first = js::to_lower_case(js::trim(value.split(',').next()?));
    (!first.is_empty()).then_some(first)
}

/// Whether the page that sent a cookie is this server's own, or one of
/// `allowed`. Without an `Origin` it is a same-origin read, or not a browser.
pub(crate) fn is_own_origin(parts: &Parts, allowed: Option<&DevWeb>) -> bool {
    let Some(origin) = header(parts, "origin") else {
        return true;
    };
    if header(parts, "sec-fetch-site").as_deref() == Some("same-origin")
        || TRUSTED_ORIGINS.contains(&origin.as_str())
        || allowed.is_some_and(|dev| {
            let mut pages = dev.origin.iter().chain(&dev.allowed_origins);
            pages.any(|page| *page == origin)
        })
    {
        return true;
    }
    let Some(host) = Url::parse(&origin).ok().and_then(|url| host_of(&url)) else {
        return false;
    };
    ["host", "x-forwarded-host"]
        .iter()
        .any(|name| first_value(header(parts, name)).as_ref() == Some(&host))
}

/// `url.host`, which leaves out a default port.
fn host_of(url: &Url) -> Option<String> {
    let host = url.host_str().filter(|host| !host.is_empty())?;
    Some(js::to_lower_case(&match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }))
}

/// Whether the address the request was made to can be read at all.
fn has_url(parts: &Parts) -> bool {
    let host = header(parts, "host").unwrap_or_else(|| "localhost".to_owned());
    Url::parse(&format!("http://{host}/")).is_ok()
}

/// The address a request was made to, without query and fragment, as `new URL`
/// writes it (`requestUrl.ts`): what a proof names.
pub(crate) fn url_of(parts: &Parts) -> Option<String> {
    let scheme = match header(parts, "x-forwarded-proto").as_deref() {
        Some("https") => "https",
        _ => "http",
    };
    let host = header(parts, "host").unwrap_or_else(|| "localhost".to_owned());
    let base = Url::parse(&format!("{scheme}://{host}")).ok()?;
    let original = parts.extensions.get::<OriginalUri>();
    let uri = original.map_or(&parts.uri, |original| &original.0);
    let path = uri.path_and_query()?.as_str();
    let mut url = match path.starts_with('/') {
        true => base.join(&format!(".{path}")),
        false => base.join(path),
    }
    .ok()?;
    url.set_query(None);
    url.set_fragment(None);
    Some(url.into())
}

/// Whether a proxy in front of this server spoke TLS with the client.
pub(crate) fn is_secure(parts: &Parts) -> bool {
    header(parts, "x-forwarded-proto").as_deref() == Some("https") && has_url(parts)
}

/// The query; of a repeated key the last value.
pub(crate) fn query(parts: &Parts) -> BTreeMap<String, String> {
    if !has_url(parts) {
        return BTreeMap::new();
    }
    let query = parts.uri.query().unwrap_or_default();
    url::form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect()
}

fn unmapped(address: &str) -> &str {
    let address = js::trim(address);
    address.strip_prefix("::ffff:").unwrap_or(address)
}

/// `net.isIP(text) !== 0`.
fn is_ip(text: &str) -> bool {
    if text.parse::<Ipv4Addr>().is_ok() {
        return true;
    }
    let (address, zone) = match text.split_once('%') {
        Some((address, zone)) => (address, Some(zone)),
        None => (text, None),
    };
    address.parse::<Ipv6Addr>().is_ok()
        && zone.is_none_or(|zone| {
            !zone.is_empty()
                && zone
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '.' | ':'))
        })
}

fn is_loopback(address: &str) -> bool {
    address
        .parse::<Ipv4Addr>()
        .is_ok_and(|address| address.is_loopback())
        || address == "::1"
}

/// The other end of the connection.
pub(crate) fn peer(parts: &Parts) -> Option<IpAddr> {
    let connected = parts.extensions.get::<ConnectInfo<SocketAddr>>()?;
    Some(connected.0.ip())
}

/// The client's address. A loopback peer is a proxy on this machine, and only
/// the entry it added to `X-Forwarded-For`, the last, is believed.
fn address(parts: &Parts) -> Option<String> {
    let peer = parts.extensions.get::<ConnectInfo<SocketAddr>>()?.0.ip();
    let peer = peer.to_string();
    let peer = unmapped(&peer);
    if is_loopback(peer) {
        // Lines of one header read as one list, as Node joins them.
        let forwarded = parts.headers.get_all("x-forwarded-for").iter().next_back();
        let forwarded = forwarded.and_then(|value| value.to_str().ok());
        let last = unmapped(
            forwarded
                .unwrap_or_default()
                .rsplit(',')
                .next()
                .unwrap_or_default(),
        );
        if is_ip(last) {
            return Some(last.to_owned());
        }
    }
    Some(peer.to_owned())
}

fn device_type(agent: &str) -> DeviceType {
    let has = |words: &[&str]| words.iter().any(|word| agent.contains(word));
    if has(&["bot", "crawler", "spider", "slurp", "curl", "wget"]) {
        DeviceType::Bot
    } else if has(&["ipad", "tablet"]) {
        DeviceType::Tablet
    } else if has(&["iphone", "mobile"]) {
        DeviceType::Mobile
    } else {
        DeviceType::Desktop
    }
}

/// Words a user agent has, in the order they are looked for, and what they mean.
type Names = [(&'static [&'static str], &'static str)];

const BROWSERS: &Names = &[
    (&["edg/", "edge/", "edga/", "edgios/"], "Edge"),
    (&["opr/", "opios/"], "Opera"),
    (&["firefox/", "fxios/"], "Firefox"),
    (&["electron/"], "Electron"),
    (&["chrome/", "crios/"], "Chrome"),
    (&["safari/"], "Safari"),
];

const SYSTEMS: &Names = &[
    (&["iphone", "ipad", "ipod"], "iOS"),
    (&["android"], "Android"),
    (&["mac os x", "macintosh"], "macOS"),
    (&["windows nt"], "Windows"),
    (&["linux"], "Linux"),
];

fn name_in(agent: &str, names: &Names) -> Option<String> {
    names
        .iter()
        .find(|(words, _)| words.iter().any(|word| agent.contains(word)))
        .map(|(_, name)| (*name).to_owned())
}

/// `deriveAuthClientMetadata`, without what a client says of itself in a body.
pub(crate) fn client(parts: &Parts) -> Client {
    let agent = header(parts, "user-agent").unwrap_or_default();
    let agent = js::trim(&agent);
    let lower = js::to_lower_case(agent);
    Client {
        label: None,
        ip_address: address(parts),
        user_agent: (!agent.is_empty()).then(|| agent.to_owned()),
        device_type: if agent.is_empty() {
            DeviceType::Unknown
        } else {
            device_type(&lower)
        },
        os: name_in(&lower, SYSTEMS),
        browser: name_in(&lower, BROWSERS),
    }
}

/// Whether a server given `host` listens beyond this machine. Only a loopback
/// address or `localhost` does not; an empty host means every interface.
pub(crate) fn is_remote_reachable(host: Option<&str>) -> bool {
    let Some(host) = host else {
        return false;
    };
    let host = js::to_lower_case(host);
    let host = host.strip_prefix('[').unwrap_or(&host);
    let host = host.strip_suffix(']').unwrap_or(host);
    let host = host.trim_end_matches('.');
    host != "localhost" && !is_loopback(host)
}

/// The names the session cookie goes by. Cookies are shared by the ports of a
/// host, so two servers must not use one name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CookieNames {
    pub name: String,
    pub legacy: Option<String>,
}

impl CookieNames {
    pub(crate) fn new(options: &ServerOptions, environment_id: &str, setup: &Setup) -> Self {
        let hash = |text: &[u8]| -> String {
            Sha256::digest(text)
                .iter()
                .take(6)
                .map(|byte| format!("{byte:02x}"))
                .collect()
        };
        if setup.desktop.is_some() {
            Self {
                name: format!("{COOKIE}_{}", options.port),
                legacy: None,
            }
        } else if !setup.development() && is_remote_reachable(options.host.as_deref()) {
            Self {
                name: format!("{COOKIE}_{}", hash(environment_id.as_bytes())),
                legacy: Some(COOKIE.to_owned()),
            }
        } else {
            let directory = options.state_dir.as_os_str().as_encoded_bytes();
            Self {
                name: format!("{COOKIE}_{}_{}", options.port, hash(directory)),
                legacy: None,
            }
        }
    }
}

/// The origin a browser on this machine reaches the server at
/// (`startupAccess.ts`, `resolveLocalOrigin`).
#[must_use]
pub fn local_origin(host: Option<&str>, port: u16) -> String {
    let bare = |host: &str| -> String {
        host.strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(host)
            .to_owned()
    };
    let host = match host.map(bare).as_deref() {
        None | Some("" | "0.0.0.0") => "127.0.0.1".to_owned(),
        Some("::") => "::1".to_owned(),
        Some(host) => host.to_owned(),
    };
    if host.contains(':') && !host.starts_with('[') {
        format!("http://[{host}]:{port}")
    } else {
        format!("http://{host}:{port}")
    }
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;
    use serde_json::Value;

    use super::*;
    use talia_app::Desktop;

    #[derive(Deserialize)]
    struct Recorded {
        hosts: Vec<Host>,
        agents: Vec<Agent>,
        addresses: Vec<Address>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Host {
        host: Option<String>,
        remote: bool,
        cookie: String,
        legacy_cookie: Option<String>,
        dev_cookie: String,
        desktop_cookie: String,
        origin: String,
    }

    #[derive(Deserialize)]
    struct Agent {
        agent: Option<String>,
        client: Value,
    }

    #[derive(Deserialize)]
    struct Address {
        peer: Option<String>,
        forwarded: Option<String>,
        address: Option<String>,
    }

    fn recorded() -> Recorded {
        serde_json::from_str(include_str!("../tests/upstream/expected/functions.json")).unwrap()
    }

    fn parts(headers: &[(&str, &str)], peer: Option<&str>) -> Parts {
        let mut request = axum::http::Request::get("/");
        for (name, value) in headers {
            request = request.header(*name, value.as_bytes());
        }
        if let Some(peer) = peer {
            let peer = SocketAddr::new(peer.parse().unwrap(), 50_000);
            request = request.extension(ConnectInfo(peer));
        }
        request.body(()).unwrap().into_parts().0
    }

    #[test]
    fn the_last_line_of_a_repeated_header_names_the_client() {
        let headers = [
            ("x-forwarded-for", "100.64.0.1"),
            ("x-forwarded-for", "198.51.100.7, 203.0.113.9"),
        ];
        let got = super::address(&parts(&headers, Some("127.0.0.1")));
        assert_eq!(got.as_deref(), Some("203.0.113.9"));
    }

    #[test]
    fn hosts_decide_as_upstream_who_can_reach_the_server() {
        for host in recorded().hosts {
            let name = host.host.as_deref();
            assert_eq!(is_remote_reachable(name), host.remote, "{name:?}");
            assert_eq!(local_origin(name, 3773), host.origin, "{name:?}");
            let options = ServerOptions {
                host: host.host.clone(),
                port: 3773,
                base_dir: "/base".into(),
                state_dir: "/srv/state".into(),
                cwd: "/".into(),
                static_dir: None,
                no_browser: true,
                auto_bootstrap_project_from_cwd: false,
            };
            let id = "7a11a000-0000-4000-8000-000000000001";
            let names = CookieNames::new(&options, id, &Setup::default());
            let expected = CookieNames {
                name: host.cookie,
                legacy: host.legacy_cookie,
            };
            assert_eq!(names, expected, "{name:?}");
            let dev = DevWeb {
                url: Some("http://localhost:5733/".into()),
                origin: Some("http://localhost:5733".into()),
                allowed_origins: Vec::new(),
            };
            let dev = Setup {
                dev: Some(dev.into()),
                desktop: None,
            };
            let desktop = Setup {
                dev: None,
                desktop: Some(Desktop::default().into()),
            };
            for (setup, name) in [(dev, host.dev_cookie), (desktop, host.desktop_cookie)] {
                let expected = CookieNames { name, legacy: None };
                assert_eq!(CookieNames::new(&options, id, &setup), expected);
            }
        }
    }

    #[test]
    fn a_client_is_described_as_upstream_does() {
        for agent in recorded().agents {
            let headers: Vec<_> = agent
                .agent
                .iter()
                .map(|a| ("user-agent", a.as_str()))
                .collect();
            let got = client(&parts(&headers, Some("10.0.0.1")));
            let got = serde_json::to_value(got).unwrap();
            assert_eq!(got, agent.client, "{:?}", agent.agent);
        }
    }

    #[test]
    fn a_forwarded_address_is_believed_as_upstream_does() {
        for address in recorded().addresses {
            let Address {
                peer,
                forwarded,
                address: expected,
            } = address;
            let headers: Vec<_> = forwarded
                .iter()
                .map(|list| ("x-forwarded-for", list.as_str()))
                .collect();
            let got = super::address(&parts(&headers, peer.as_deref()));
            assert_eq!(got, expected, "{peer:?} {forwarded:?}");
        }
    }
}
