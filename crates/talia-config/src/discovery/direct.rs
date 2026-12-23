//! The addresses at which other devices reach this server without a relay
//! (`environment/DirectEndpoints.ts`). They are only told; the server listens
//! where its options say.
//!
//! The address `tailscale serve` gives is not here: the option for it is not
//! built.

use std::collections::HashSet;
use std::fs;
use std::net::IpAddr;
use std::path::Path;

use serde_json::{Value, json};

use super::host;
use super::interfaces::Interface;

/// Where the server listens and what the machine has.
#[derive(Clone, Copy, Debug)]
pub struct Bound<'a> {
    pub host: Option<&'a str>,
    pub port: u16,
    pub linux: bool,
    pub interfaces: &'a [Interface],
    /// A cloud VM's private network is its provider's, which no client shares.
    pub on_cloud_vm: bool,
    pub isolated_bridges: &'a HashSet<String>,
}

fn is_tailscale_interface(interface: &Interface) -> bool {
    interface.name.to_ascii_lowercase().starts_with("tailscale")
        || interface
            .addresses
            .iter()
            .any(|ip| ip.is_ipv6() && host::is_tailnet(&ip.to_string()))
}

/// Credentials travel over HTTP: public addresses would leak them.
fn may_be_told(address: IpAddr) -> bool {
    matches!(address, IpAddr::V4(v4) if !v4.is_loopback()) && host::is_private_address(address)
}

/// `resolveBoundEndpoints`, as `ServerDirectEndpoint` values.
#[must_use]
pub fn bound_endpoints(bound: &Bound<'_>) -> Vec<Value> {
    if host::is_loopback_bind(bound.host) {
        return Vec::new();
    }
    let tailscale: HashSet<String> = bound
        .interfaces
        .iter()
        .filter(|interface| is_tailscale_interface(interface))
        .flat_map(|interface| interface.addresses.iter().map(ToString::to_string))
        .collect();
    let wildcard = bound.host.is_some_and(host::is_wildcard);
    let addresses: Vec<String> = if wildcard {
        bound
            .interfaces
            .iter()
            .filter(|interface| {
                !interface.internal
                    && !host::is_virtual_interface(&interface.name, bound.linux)
                    && !bound.isolated_bridges.contains(&interface.name)
            })
            .flat_map(|interface| &interface.addresses)
            .filter(|ip| may_be_told(**ip))
            .map(ToString::to_string)
            .collect()
    } else {
        let host = bound.host.unwrap_or_default();
        let told = host
            .parse::<IpAddr>()
            .is_ok_and(|ip| may_be_told(ip) || ip.is_ipv6() && host::is_tailnet(host));
        told.then(|| host.to_owned()).into_iter().collect()
    };
    let mut seen = HashSet::new();
    addresses
        .into_iter()
        .filter(|address| seen.insert(address.clone()))
        .filter(|address| !bound.on_cloud_vm || tailscale.contains(address))
        .map(|address| {
            let kind = if tailscale.contains(&address) {
                "tailnet"
            } else {
                "lan"
            };
            let url = format!("http://{}:{}/", host::for_url(&address), bound.port);
            json!({ "kind": kind, "httpBaseUrl": url })
        })
        .collect()
}

/// Whether `name` leads to a network card, itself or through the devices under
/// it (a bond, a VLAN).
fn reaches_hardware(root: &Path, name: &str, depth: u8) -> bool {
    let device = root.join(name);
    if device.join("device").exists() {
        return true;
    }
    if depth == 0 {
        return false;
    }
    let Ok(entries) = fs::read_dir(&device) else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry
            .file_name()
            .to_str()
            .and_then(|file| file.strip_prefix("lower_"))
            .is_some_and(|lower| reaches_hardware(root, lower, depth - 1))
    })
}

/// Linux bridges with no port leading to a network card, such as a container
/// network under any name. `root` is `/sys/class/net`.
#[must_use]
pub fn isolated_bridges(root: &Path, names: &[&str]) -> HashSet<String> {
    names
        .iter()
        .filter(|name| {
            let bridge = root.join(name);
            bridge.join("bridge").exists()
                && !fs::read_dir(bridge.join("brif")).is_ok_and(|ports| {
                    ports.flatten().any(|port| {
                        port.file_name()
                            .to_str()
                            .is_some_and(|port| reaches_hardware(root, port, 3))
                    })
                })
        })
        .map(|name| (*name).to_owned())
        .collect()
}
