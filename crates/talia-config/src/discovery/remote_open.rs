//! How an editor on another device reaches this machine over SSH
//! (`environment/RemoteOpenTargets.ts`): the tailnet name, then the mDNS name,
//! each only when something there answers for SSH.

use std::collections::HashSet;
use std::net::IpAddr;

use serde_json::{Map, Value, json};

use super::host;
use super::machine::Machine;

const SSH_PORT: u16 = 22;
/// sshd drops connections past ten that have not signed in; a Docker host
/// lists an address for every bridge.
const PROBE_BATCH: usize = 4;

struct Tailscale {
    running: Option<bool>,
    name: Option<String>,
    ipv4: Vec<String>,
}

/// `parseTailscaleStatus`, `None` where it is no status.
fn parse_status(text: &str) -> Option<Tailscale> {
    let status: Value = serde_json::from_str(text).ok()?;
    let status = status.as_object()?;
    let own = status.get("Self");
    if own.is_some_and(|own| !own.is_object()) {
        return None;
    }
    let name = own
        .and_then(|own| own["DNSName"].as_str())
        .map(|name| {
            let name = talia_prims::js::trim(name);
            name.strip_suffix('.').unwrap_or(name).to_owned()
        })
        .filter(|name| !name.is_empty());
    let ipv4 = own
        .and_then(|own| own["TailscaleIPs"].as_array())
        .map(|addresses| {
            addresses
                .iter()
                .filter_map(Value::as_str)
                .filter(|address| host::is_shared_address(address))
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();
    Some(Tailscale {
        running: status.get("BackendState").map(|state| state == "Running"),
        name,
        ipv4,
    })
}

/// `RunSSH`, unless `tailscale down` cleared `WantRunning`.
fn parse_ssh_enabled(text: &str) -> bool {
    serde_json::from_str::<Value>(text)
        .is_ok_and(|prefs| prefs["RunSSH"] == true && prefs["WantRunning"] != Value::Bool(false))
}

async fn any_listens(machine: &dyn Machine, addresses: &[String]) -> bool {
    for batch in addresses.chunks(PROBE_BATCH) {
        let probes = batch
            .iter()
            .map(|address| machine.listens(address, SSH_PORT));
        if futures_util::future::join_all(probes).await.contains(&true) {
            return true;
        }
    }
    false
}

fn link_local(address: &str) -> bool {
    let mut start = address.bytes().map(|byte| byte.to_ascii_lowercase());
    let head = [
        start.next(),
        start.next(),
        start.next(),
        start.next(),
        start.next(),
    ];
    matches!(
        head,
        [Some(b'f'), Some(b'e'), Some(b'8' | b'9' | b'a' | b'b'), Some(third), Some(b':')]
            if third.is_ascii_hexdigit()
    )
}

fn unique(addresses: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    addresses
        .into_iter()
        .filter(|address| seen.insert(address.clone()))
        .collect()
}

fn target(kind: &str, host: &str, username: Option<&String>) -> Value {
    let mut target = Map::new();
    target.insert("kind".to_owned(), json!(kind));
    target.insert("host".to_owned(), json!(host));
    if let Some(username) = username {
        target.insert("username".to_owned(), json!(username));
    }
    Value::Object(target)
}

/// The targets, the best first, as `RemoteOpenTarget` values.
pub async fn discover(machine: &dyn Machine) -> Vec<Value> {
    let username = machine.username();
    let status = machine
        .tailscale(&["status", "--json"])
        .await
        .and_then(|text| parse_status(&text));
    let name = status
        .as_ref()
        .filter(|status| status.running != Some(false))
        .and_then(|status| status.name.clone());
    let interfaces = machine.interfaces();
    let resolved = machine.resolved_addresses().await;
    let own = unique(
        interfaces
            .iter()
            .flat_map(|interface| &interface.addresses)
            .chain(&resolved)
            .map(IpAddr::to_string),
    );
    // Status lists only IPv4; the tailnet's IPv6 address is on an interface.
    let tailnet = unique(
        status
            .iter()
            .flat_map(|status| status.ipv4.clone())
            .chain(own.iter().filter(|a| host::is_tailnet(a)).cloned()),
    );

    let mut targets = Vec::new();
    // Each address a peer dials: sshd may listen on one alone, and Tailscale
    // SSH needs no sshd.
    if let Some(name) = name {
        let route = any_listens(machine, &tailnet).await
            || machine
                .tailscale(&["debug", "prefs"])
                .await
                .is_some_and(|prefs| parse_ssh_enabled(&prefs));
        if route {
            targets.push(target("tailscale", &name, username.as_ref()));
        }
    }

    // Dialing a VPN tunnel's address can loop inside the VPN client.
    let tunnels: HashSet<String> = interfaces
        .iter()
        .filter(|interface| interface.mac == [0; 6])
        .flat_map(|interface| interface.addresses.iter().map(ToString::to_string))
        .collect();
    let lan: Vec<String> = own
        .into_iter()
        .filter(|address| {
            !host::is_local_loopback(address)
                && !link_local(address)
                && !tailnet.contains(address)
                && !tunnels.contains(address)
        })
        .collect();
    if !any_listens(machine, &lan).await {
        return targets;
    }

    // macOS publishes its own Bonjour name, which can differ from the hostname.
    let label = match machine.local_host_name().await {
        Some(name) if !name.is_empty() => name,
        _ => {
            let hostname = machine.hostname();
            let first = hostname.split('.').next().unwrap_or_default();
            talia_prims::js::trim(first).to_owned()
        }
    };
    if !label.is_empty() {
        targets.push(target("mdns", &format!("{label}.local"), username.as_ref()));
    }
    targets
}
