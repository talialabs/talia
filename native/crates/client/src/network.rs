//! Where the server can be reached, as far as it says: its sign-in policy and the addresses it lists
//! (`directEndpoints`). This app does not start the server, so it changes none of it: the words are
//! those the web app says in a browser (`ConnectionsSettings.tsx`, `ConnectionsSettings.logic.ts`).

use std::net::IpAddr;

use serde_json::Value;
use url::{Host, Url};

use crate::access::loopback;

/// The scope under which the web app shows where the server listens.
pub const MAINTAIN: &str = "environment:maintain";

/// Whether others can reach the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exposure {
    Open,
    ThisMachine,
    Unknown,
}

impl Exposure {
    /// `isServerNetworkAccessible`: a server on loopback that lists an address is reached through
    /// Tailscale Serve.
    #[must_use]
    pub fn of(policy: Option<&str>, config: &Value) -> Self {
        match policy {
            Some("remote-reachable") => Self::Open,
            Some("loopback-browser") if withheld(config) || !endpoints(config).is_empty() => {
                Self::Open
            }
            Some("loopback-browser") => Self::ThisMachine,
            _ => Self::Unknown,
        }
    }

    #[must_use]
    pub fn said(self) -> &'static str {
        match self {
            Self::Open => {
                "Remote access is already configured. Change network exposure where the server \
                 starts."
            }
            Self::ThisMachine => {
                "Only this machine can connect. Restart with a non-loopback host for remote pairing."
            }
            Self::Unknown => "Network exposure information is unavailable.",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndpointKind {
    Lan,
    Tailnet,
    /// Published by `tailscale serve`.
    TailscaleHttps,
}

/// One address the server lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    /// Without a slash at its end, as [`crate::access::addresses`] has it.
    pub url: String,
    pub kind: EndpointKind,
}

impl Endpoint {
    /// The name the web app's desktop gives it.
    #[must_use]
    pub fn label(&self) -> &'static str {
        match self.kind {
            EndpointKind::Lan => "Local network",
            EndpointKind::Tailnet => "Tailscale IP",
            EndpointKind::TailscaleHttps => "Tailscale HTTPS",
        }
    }

    /// `endpointShareHint`.
    #[must_use]
    pub fn audience(&self) -> &'static str {
        match self.kind {
            EndpointKind::Lan => "Devices on the same network",
            EndpointKind::Tailnet | EndpointKind::TailscaleHttps => {
                "Devices on your private network"
            }
        }
    }
}

/// What stands in a configuration in the place of the addresses, where the way that it came over is
/// none to learn them over.
pub(crate) const WITHHELD: &str = "directEndpointsWithheld";

/// Whether the server lists addresses that this app shows only over another way to it.
#[must_use]
pub fn withheld(config: &Value) -> bool {
    config[WITHHELD] == true
}

/// The same of those for the devices of the machine's account alone.
pub(crate) const AT_HOME_WITHHELD: &str = "accountOnlyWithheld";

/// The addresses at which only the devices of the machine's account get in, where the server tells
/// this one of them.
#[must_use]
pub fn at_home(config: &Value) -> Vec<String> {
    let listed = config["directEndpoints"].as_array().into_iter().flatten();
    { listed.filter(|one| crate::access::is_account_only(one)) }
        .filter_map(|one| one["httpBaseUrl"].as_str())
        .map(|url| url.trim_end_matches('/').to_owned())
        .collect()
}

/// Whether the server told of any when it was last heard, shown or not.
#[must_use]
pub fn is_open_at_home(config: &Value) -> bool {
    config[AT_HOME_WITHHELD] == true || !at_home(config).is_empty()
}

/// What stands on the page in their place.
pub const WITHHELD_SAID: &str = "Shown when connected over Talia Connect, HTTPS or SSH.";

/// The same for the address of the machine's Talia Connect tunnel, which the account has too.
pub const TUNNEL_WITHHELD_SAID: &str = "Shown when connected over Talia Connect, HTTPS or SSH, or \
     when you are signed in to the account that this machine is in.";

/// The addresses the server lists, in its order.
#[must_use]
pub fn endpoints(config: &Value) -> Vec<Endpoint> {
    let listed = config["directEndpoints"].as_array().into_iter().flatten();
    // Those stand in the row of their own switch.
    let listed = listed.filter(|one| !crate::access::is_account_only(one));
    let mut all: Vec<Endpoint> = Vec::new();
    for one in listed {
        let Some(url) = one["httpBaseUrl"].as_str() else {
            continue;
        };
        let url = url.trim_end_matches('/').to_owned();
        let kind = match one["kind"].as_str() {
            Some("lan") => EndpointKind::Lan,
            Some("tailnet") if url.starts_with("https://") => EndpointKind::TailscaleHttps,
            Some("tailnet") => EndpointKind::Tailnet,
            _ => continue,
        };
        if !all.iter().any(|one| one.url == url) {
            all.push(Endpoint { url, kind });
        }
    }
    all
}

/// `localEnvironmentMcpUrl`: agents sign in over https or loopback only.
#[must_use]
pub fn mcp_url(origin: &str) -> Option<String> {
    let mut url = Url::parse(origin).ok()?;
    if url.scheme() != "https" && !(url.scheme() == "http" && loopback(origin)) {
        return None;
    }
    url.set_path("/mcp");
    url.set_query(None);
    url.set_fragment(None);
    Some(url.to_string())
}

/// What the row "MCP URL" says.
#[must_use]
pub fn mcp_said(url: &str) -> String {
    if loopback(url) {
        format!("Give this URL to an agent running on this machine: {url}")
    } else {
        format!("Give this URL to an agent that can reach this environment: {url}")
    }
}

/// The same for the address of the machine's Talia Connect tunnel. `reached`: what the machine found
/// when it last looked at it from outside.
#[must_use]
pub fn mcp_said_over_connect(url: &str, reached: Option<bool>) -> String {
    let said = match reached {
        Some(true) => "Tunnel connected. Give this URL to a hosted agent, such as ChatGPT",
        Some(false) => {
            "Talia Connect is unreachable right now, so a hosted agent can use this URL after the \
             tunnel recovers"
        }
        None => "Give this URL to a hosted agent, such as ChatGPT",
    };
    format!("{said}: {url}")
}

/// Whether an app that runs in somebody's cloud can reach it, as far as the address tells: https,
/// and not a name or number of this machine, a local network or a tailnet.
#[must_use]
pub fn public(address: &str) -> bool {
    let Ok(url) = Url::parse(address) else {
        return false;
    };
    if url.scheme() != "https" || loopback(address) {
        return false;
    }
    let inner = |ip: IpAddr| match ip {
        // 100.64.0.0/10 is where Tailscale numbers machines.
        IpAddr::V4(v4) => {
            v4.is_private()
                || v4.is_link_local()
                || (v4.octets()[0] == 100 && (v4.octets()[1] & 0xc0) == 64)
        }
        IpAddr::V6(v6) => v6.is_unique_local() || v6.is_unicast_link_local(),
    };
    match url.host() {
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.');
            let near = [".ts.net", ".local", ".lan", ".home.arpa"];
            name.contains('.') && name != "home.arpa" && !near.iter().any(|end| name.ends_with(end))
        }
        Some(Host::Ipv4(ip)) => !inner(IpAddr::V4(ip)),
        Some(Host::Ipv6(ip)) => !inner(IpAddr::V6(ip)),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_exposure_is_the_policy_and_the_list() {
        let none = json!({});
        let listed = json!({"directEndpoints": [
            {"kind": "tailnet", "httpBaseUrl": "https://box.tail1.ts.net/"}]});
        let of = Exposure::of;
        assert_eq!(of(Some("remote-reachable"), &none), Exposure::Open);
        assert_eq!(of(Some("loopback-browser"), &none), Exposure::ThisMachine);
        assert_eq!(of(Some("loopback-browser"), &listed), Exposure::Open);
        assert_eq!(
            of(Some("desktop-managed-local"), &listed),
            Exposure::Unknown
        );
        assert_eq!(of(None, &listed), Exposure::Unknown);
        // Not as if there were none.
        let withheld = json!({WITHHELD: true});
        assert_eq!(of(Some("loopback-browser"), &withheld), Exposure::Open);
    }

    #[test]
    fn a_port_for_the_account_alone_is_open_to_nobody_else() {
        let listed = json!({"directEndpoints": [{"kind": "lan", "accountOnly": true,
            "httpBaseUrl": "http://192.168.1.20:3773/"}]});
        for config in [&listed, &json!({AT_HOME_WITHHELD: true})] {
            let exposure = Exposure::of(Some("loopback-browser"), config);
            assert_eq!(exposure, Exposure::ThisMachine);
            assert!(is_open_at_home(config) && endpoints(config).is_empty());
        }
        assert_eq!(at_home(&listed), ["http://192.168.1.20:3773"]);
        assert!(!is_open_at_home(&json!({WITHHELD: true})));
    }

    #[test]
    fn the_listed_addresses_are_told_apart() {
        let config = json!({"directEndpoints": [
            {"kind": "lan", "httpBaseUrl": "http://192.168.1.20:4773/"},
            {"kind": "tailnet", "httpBaseUrl": "http://100.101.1.2:4773/"},
            {"kind": "tailnet", "httpBaseUrl": "https://box.tail1.ts.net/"},
            {"kind": "carrier-pigeon", "httpBaseUrl": "https://elsewhere.example/"},
            {"kind": "lan", "httpBaseUrl": "http://192.168.7.7:4773/", "accountOnly": true},
            {"kind": "lan", "httpBaseUrl": "http://192.168.1.20:4773"},
        ]});
        let said: Vec<_> = { endpoints(&config).into_iter() }
            .map(|one| (one.label(), one.url))
            .collect();
        assert_eq!(
            said,
            [
                ("Local network", "http://192.168.1.20:4773".to_owned()),
                ("Tailscale IP", "http://100.101.1.2:4773".to_owned()),
                ("Tailscale HTTPS", "https://box.tail1.ts.net".to_owned()),
            ]
        );
    }

    #[test]
    fn an_agent_is_given_https_or_loopback() {
        assert_eq!(
            mcp_url("http://127.0.0.1:4773").as_deref(),
            Some("http://127.0.0.1:4773/mcp")
        );
        assert_eq!(
            mcp_url("https://box.example/x?y=1#z").as_deref(),
            Some("https://box.example/mcp")
        );
        assert_eq!(mcp_url("http://192.168.1.20:4773"), None);
        assert!(mcp_said("http://127.0.0.1:4773/mcp").contains("on this machine"));
        let far = "https://box.example/mcp";
        for (reached, said) in [
            (
                Some(true),
                "Tunnel connected. Give this URL to a hosted agent",
            ),
            (Some(false), "Talia Connect is unreachable right now"),
            (None, "Give this URL to a hosted agent"),
        ] {
            let words = mcp_said_over_connect(far, reached);
            assert!(words.starts_with(said) && words.ends_with(far), "{words}");
        }
        assert!(public(far));
        for near in [
            "http://box.example",
            "https://box.tail1.ts.net",
            "https://box.local",
            "https://box.lan",
            "https://box.home.arpa",
            "https://box",
            "https://10.0.0.2",
            "https://100.101.1.2",
            "https://[fd00::1]",
            "https://localhost",
        ] {
            assert!(!public(near), "{near}");
        }
    }
}
