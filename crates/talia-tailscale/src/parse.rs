//! What the program prints, read as upstream reads it.

use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use serde_json::{Map, Value};

/// `TailscaleStatus`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// `tailscale down` keeps the machine's name, so a name alone does not
    /// say that the tailnet is reachable. None when the program does not say.
    pub running: Option<bool>,
    pub magic_dns_name: Option<String>,
    pub tailnet_ipv4_addresses: Vec<String>,
    /// `serve --https` needs this capability; None when the program names none.
    pub https_serve_enabled: Option<bool>,
}

/// A key that may be missing and otherwise must be an object, as
/// `Schema.optional(Schema.Struct(..))` reads it (`null` is not missing).
fn optional<'a>(
    object: &'a Map<String, Value>,
    key: &str,
) -> Option<Option<&'a Map<String, Value>>> {
    match object.get(key) {
        None => Some(None),
        Some(Value::Object(found)) => Some(Some(found)),
        Some(_) => None,
    }
}

/// The same for a map as Go writes it: an empty one can be `null`.
fn go_map<'a>(object: &'a Map<String, Value>, key: &str) -> Option<Option<&'a Map<String, Value>>> {
    match object.get(key) {
        Some(Value::Null) => Some(None),
        _ => optional(object, key),
    }
}

/// The same for a string.
fn optional_text<'a>(object: &'a Map<String, Value>, key: &str) -> Option<Option<&'a str>> {
    match object.get(key) {
        None => Some(None),
        Some(Value::String(found)) => Some(Some(found)),
        Some(_) => None,
    }
}

/// `Number.parseInt(text, 10)`.
fn parse_int(text: &str) -> Option<i64> {
    let text = talia_prims::js::trim(text);
    let (sign, digits) = match text.strip_prefix(['-', '+']) {
        Some(rest) if text.starts_with('-') => (-1, rest),
        Some(rest) => (1, rest),
        None => (1, text),
    };
    let end = digits
        .find(|next: char| !next.is_ascii_digit())
        .unwrap_or(digits.len());
    let digits = digits.get(..end)?;
    if digits.is_empty() {
        return None;
    }
    Some(sign * digits.parse::<i64>().unwrap_or(i64::MAX))
}

/// `isTailscaleIpv4Address`.
fn is_tailscale_ipv4(address: &str) -> bool {
    let parts: Vec<Option<i64>> = address.split('.').map(parse_int).collect();
    let [Some(first), Some(second), Some(third), Some(fourth)] = parts[..] else {
        return false;
    };
    [first, second, third, fourth]
        .iter()
        .all(|part| (0..=255).contains(part))
        && first == 100
        && (64..=127).contains(&second)
}

/// `parseTailscaleStatus`; None for what it does not decode.
#[must_use]
pub fn status(text: &str) -> Option<Status> {
    let parsed = talia_json::parse(text).ok()?;
    let parsed = parsed.as_object()?;
    let own = optional(parsed, "Self")?;
    let of_own = |key: &str| own.and_then(|own| own.get(key));
    let magic_dns_name = of_own("DNSName")
        .and_then(Value::as_str)
        .map(|name| {
            let name = talia_prims::js::trim(name);
            name.strip_suffix('.').unwrap_or(name).to_owned()
        })
        .filter(|name| !name.is_empty());
    let tailnet_ipv4_addresses = of_own("TailscaleIPs")
        .and_then(Value::as_array)
        .map(|addresses| {
            addresses
                .iter()
                .filter_map(Value::as_str)
                .filter(|address| is_tailscale_ipv4(address))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    Some(Status {
        running: parsed
            .get("BackendState")
            .map(|state| state.as_str() == Some("Running")),
        magic_dns_name,
        tailnet_ipv4_addresses,
        https_serve_enabled: of_own("CapMap")
            .and_then(Value::as_object)
            .map(|capabilities| capabilities.contains_key("https")),
    })
}

/// `buildTailscaleHttpsBaseUrl`; None for a name no address has.
#[must_use]
pub fn https_base_url(magic_dns_name: &str, serve_port: u16) -> Option<String> {
    let mut url = url::Url::parse(&format!("https://{magic_dns_name}")).ok()?;
    if serve_port != crate::DEFAULT_SERVE_PORT {
        url.set_port(Some(serve_port)).ok()?;
    }
    url.set_path("/");
    Some(url.into())
}

/// The server a route may lead to: the address it listens on, without
/// brackets, and its port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub host: String,
    pub port: u16,
}

/// `TailscaleServeRoute`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Route {
    pub serve_port: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mount: Option<String>,
    /// The machine name a web route serves under.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// A target, such as a name, that may dial this server or another service
    /// on the same port.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ambiguous: Option<String>,
    /// The Tailscale Service it belongs to, or `foreground`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
}

struct Handler {
    mount: String,
    proxy: Option<String>,
}

#[derive(Default)]
struct Config {
    /// The port and what it forwards to.
    tcp: Vec<(String, Option<String>)>,
    /// `<host>:<port>` and its handlers.
    web: Vec<(String, Vec<Handler>)>,
}

fn config(object: &Map<String, Value>) -> Option<Config> {
    let mut read = Config::default();
    for (port, handler) in optional(object, "TCP")?.into_iter().flatten() {
        let forward = optional_text(handler.as_object()?, "TCPForward")?;
        read.tcp.push((port.clone(), forward.map(str::to_owned)));
    }
    for (host_port, site) in optional(object, "Web")?.into_iter().flatten() {
        let mut handlers = Vec::new();
        for (mount, handler) in optional(site.as_object()?, "Handlers")?
            .into_iter()
            .flatten()
        {
            let proxy = optional_text(handler.as_object()?, "Proxy")?;
            handlers.push(Handler {
                mount: mount.clone(),
                proxy: proxy.map(str::to_owned),
            });
        }
        read.web.push((host_port.clone(), handlers));
    }
    Some(read)
}

struct ServeStatus {
    own: Config,
    services: Vec<(String, Config)>,
    foreground: Vec<Config>,
}

fn serve_status(text: &str) -> Option<ServeStatus> {
    let parsed = talia_json::parse(text).ok()?;
    // A node without any Serve configuration prints `null`.
    if parsed.is_null() {
        return Some(ServeStatus {
            own: Config::default(),
            services: Vec::new(),
            foreground: Vec::new(),
        });
    }
    let object = parsed.as_object()?;
    let nested = |key: &str| -> Option<Vec<(String, Config)>> {
        optional(object, key)?
            .into_iter()
            .flatten()
            .map(|(name, value)| Some((name.clone(), config(value.as_object()?)?)))
            .collect()
    };
    Some(ServeStatus {
        own: config(object)?,
        services: nested("Services")?,
        foreground: nested("Foreground")?
            .into_iter()
            .map(|(_, config)| config)
            .collect(),
    })
}

/// Whether Funnel lets the public reach `host_port` (`<name>:<port>`): the
/// `AllowFunnel` of Tailscale's `ipn.ServeConfig`, the node's own or one of a
/// foreground `funnel`. None when the status cannot be read. talia's own;
/// upstream does not look.
#[must_use]
pub fn funnel_on(text: &str, host_port: &str) -> Option<bool> {
    let parsed = talia_json::parse(text).ok()?;
    // A node without any Serve configuration prints `null`.
    if parsed.is_null() {
        return Some(false);
    }
    let allows = |config: &Value| {
        let allowed = config.get("AllowFunnel").and_then(Value::as_object);
        allowed
            .into_iter()
            .flatten()
            .any(|(name, on)| name.eq_ignore_ascii_case(host_port) && on.as_bool() == Some(true))
    };
    let foreground = parsed.as_object()?.get("Foreground");
    let mut sessions = foreground.and_then(Value::as_object).into_iter().flatten();
    Some(allows(&parsed) || sessions.any(|(_, config)| allows(config)))
}

/// Whether Funnel is on for `serve_port`, under whatever name: before talia
/// publishes there. None when that cannot be read, also where only a part of it
/// is not as Tailscale writes it. talia's own; upstream does not look.
#[must_use]
pub fn funnel_on_port(text: &str, serve_port: u16) -> Option<bool> {
    let parsed = talia_json::parse(text).ok()?;
    if parsed.is_null() {
        return Some(false);
    }
    let parsed = parsed.as_object()?;
    let sessions = go_map(parsed, "Foreground")?.into_iter().flatten();
    let mut configs = vec![parsed];
    for (_, session) in sessions {
        configs.push(session.as_object()?);
    }
    let mut on = false;
    for config in configs {
        for (host_port, allowed) in go_map(config, "AllowFunnel")?.into_iter().flatten() {
            let (_, port) = host_port.rsplit_once(':')?;
            let port: u16 = port.parse().ok()?;
            on |= allowed.as_bool()? && port == serve_port;
        }
    }
    Some(on)
}

/// `Number(text)` where it is a whole number.
fn whole_number(text: &str) -> Option<i64> {
    let text = talia_prims::js::trim(text);
    if text.is_empty() {
        return Some(0);
    }
    let number: f64 = text.parse().ok()?;
    #[allow(clippy::cast_possible_truncation)]
    (number.fract() == 0.0).then_some(number as i64)
}

/// The port after the last `:` of `<host>:<port>`, and the host before it.
fn host_and_port(host_port: &str) -> (&str, Option<i64>) {
    match host_port.rsplit_once(':') {
        Some((host, port)) => (host, whole_number(port)),
        // As JavaScript's `slice(0, -1)` and `slice(0)`.
        None => {
            let mut host = host_port.chars();
            host.next_back();
            (host.as_str(), whole_number(host_port))
        }
    }
}

/// `normalizeHostname`.
fn normalize_host(host: &str) -> String {
    let host = host.to_lowercase();
    let host = host.strip_prefix('[').unwrap_or(&host);
    let host = host.strip_suffix(']').unwrap_or(host);
    host.trim_end_matches('.').to_owned()
}

fn matches(pattern: &'static LazyLock<Option<Regex>>, text: &str) -> bool {
    pattern
        .as_ref()
        .is_some_and(|pattern| pattern.is_match(text))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    Exact,
    /// The proxy may dial this server or something else.
    Either,
}

/// `reaches`: whether a proxy to `hostname` dials `bind_host`.
fn reaches(hostname: &str, bind_host: &str) -> Option<Reach> {
    static MAPPED: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"^::ffff:([0-9a-f]{1,4}):([0-9a-f]{1,4})$").ok());
    static IPV4: LazyLock<Option<Regex>> = LazyLock::new(|| {
        let part = r"(?:25[0-5]|2[0-4][0-9]|1[0-9][0-9]|[1-9]?[0-9])";
        Regex::new(&format!(r"^{part}\.{part}\.{part}\.{part}$")).ok()
    });
    let mut address = normalize_host(hostname);
    // Compare IPv6 by value.
    if address.contains(':')
        && let Ok(url) = url::Url::parse(&format!("http://[{address}]"))
        && let Some(host) = url.host_str()
    {
        address = normalize_host(host);
    }
    // An IPv4-mapped address can be written as hex.
    let mapped = MAPPED.as_ref().and_then(|pattern| {
        let found = pattern.captures(&address)?;
        let part = |index| u32::from_str_radix(&found[index], 16).ok();
        let (high, low) = (part(1)?, part(2)?);
        Some(format!(
            "{}.{}.{}.{}",
            high >> 8,
            high & 0xff,
            low >> 8,
            low & 0xff
        ))
    });
    if let Some(mapped) = mapped {
        address = mapped;
    } else if let Some(rest) = address.strip_prefix("::ffff:") {
        address = rest.to_owned();
    }
    // Strict, as Go's ParseIP is; anything else goes to the resolver.
    if !address.contains(':') && !matches(&IPV4, &address) {
        return Some(Reach::Either);
    }
    if address == "::" {
        return matches!(bind_host, "127.0.0.1" | "::1").then_some(Reach::Either);
    }
    let dialed = if address == "0.0.0.0" {
        "127.0.0.1"
    } else {
        &address
    };
    (dialed == bind_host).then_some(Reach::Exact)
}

/// `expandProxy`: the URL Tailscale's proxy dials for a handler's `Proxy`.
fn expand_proxy(proxy: &str) -> String {
    if !proxy.is_empty() && proxy.bytes().all(|byte| byte.is_ascii_digit()) {
        format!("http://127.0.0.1:{proxy}")
    } else if let Some(rest) = proxy.strip_prefix("https+insecure://") {
        format!("https://{rest}")
    } else if ["http://", "https://", "unix:"]
        .iter()
        .any(|known| proxy.starts_with(known))
    {
        proxy.to_owned()
    } else {
        format!("http://{proxy}")
    }
}

/// `dialedHostPort`: as Go's `url.Parse` reads it. None for a Unix socket.
fn dialed_host_port(url: &str) -> Option<(String, String)> {
    static URL: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(r"(?i)^(https?|tcp)://(?:[^@/?#]*@)?(\[[^\]]*\]|[^/?#:]*)(?::([0-9]*))?").ok()
    });
    let found = URL.as_ref()?.captures(url)?;
    let port = found.get(3).map_or("", |port| port.as_str());
    let port = if !port.is_empty() {
        port
    } else if found[1].eq_ignore_ascii_case("https") {
        "443"
    } else {
        "80"
    };
    Some((found[2].to_owned(), port.to_owned()))
}

/// How the proxy target `url` reaches `target`, and the name it dials.
fn reaches_target(url: &str, target: &Target) -> Option<(Reach, String)> {
    let (host, port) = dialed_host_port(url)?;
    // Go reads the port as a decimal number, so 03773 is 3773.
    if whole_number(&port) != Some(i64::from(target.port)) {
        return None;
    }
    Some((reaches(&host, &target.host)?, host))
}

/// `parseTailscaleServeRoutesTo`: None when the status cannot be read.
#[must_use]
pub fn routes_to(text: &str, target: &Target) -> Option<Vec<Route>> {
    let status = serve_status(text)?;
    let mut routes = Vec::new();
    let mut add = |config: &Config, owner: Option<&str>| {
        let reached = |url: &str| {
            let (reach, host) = reaches_target(url, target)?;
            Some((reach == Reach::Either).then_some(host))
        };
        for (port, forward) in &config.tcp {
            let reach = forward
                .as_deref()
                .filter(|forward| !forward.starts_with("unix:"))
                .and_then(|forward| reached(&format!("tcp://{forward}")));
            if let (Some(ambiguous), Some(serve_port)) = (reach, whole_number(port)) {
                routes.push(Route {
                    serve_port,
                    mount: None,
                    host: None,
                    ambiguous,
                    owner: owner.map(str::to_owned),
                });
            }
        }
        for (host_port, handlers) in &config.web {
            let (host, Some(serve_port)) = host_and_port(host_port) else {
                continue;
            };
            for handler in handlers {
                let Some(proxy) = &handler.proxy else {
                    continue;
                };
                if let Some(ambiguous) = reached(&expand_proxy(proxy)) {
                    routes.push(Route {
                        serve_port,
                        mount: Some(handler.mount.clone()),
                        host: Some(host.to_owned()),
                        ambiguous,
                        owner: owner.map(str::to_owned),
                    });
                }
            }
        }
    };
    add(&status.own, None);
    for (name, service) in &status.services {
        add(service, Some(name));
    }
    for session in &status.foreground {
        add(session, Some("foreground"));
    }
    Some(routes)
}

/// A handler at the root of a Serve port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Holder {
    Ours,
    /// Another one, which dials a port of this machine.
    Loopback {
        host: String,
        port: u16,
    },
    Other,
}

/// `isLocalLoopbackHost`.
fn is_loopback_host(host: &str) -> bool {
    let host = normalize_host(host);
    if host == "localhost" || host == "::1" {
        return true;
    }
    let parts: Vec<Option<i64>> = host.split('.').map(whole_number).collect();
    parts.len() == 4
        && parts
            .iter()
            .all(|part| part.is_some_and(|part| (0..=255).contains(&part)))
        && parts.first() == Some(&Some(127))
}

/// `parseTailscaleServeRootHolders`: what answers at the root of `serve_port`
/// outside any Tailscale Service, which is where this server is published.
#[must_use]
pub fn root_holders(text: &str, serve_port: u16, target: &Target) -> Option<Vec<Holder>> {
    let status = serve_status(text)?;
    let wanted = serve_port.to_string();
    let mut holders = Vec::new();
    if status
        .own
        .tcp
        .iter()
        .any(|(port, forward)| *port == wanted && forward.is_some())
    {
        holders.push(Holder::Other);
    }
    for (host_port, handlers) in &status.own.web {
        let root = handlers.iter().find(|handler| handler.mount == "/");
        let (_, port) = host_and_port(host_port);
        let Some(root) = root.filter(|_| port == Some(i64::from(serve_port))) else {
            continue;
        };
        let Some(proxy) = &root.proxy else {
            holders.push(Holder::Other);
            continue;
        };
        let url = expand_proxy(proxy);
        if reaches_target(&url, target).is_some() {
            holders.push(Holder::Ours);
            continue;
        }
        holders.push(match dialed_host_port(&url) {
            Some((host, port)) if is_loopback_host(&host) => Holder::Loopback {
                host: normalize_host(&host),
                // Nothing listens on a number that is no port.
                port: port.parse().unwrap_or(0),
            },
            _ => Holder::Other,
        });
    }
    Some(holders)
}
