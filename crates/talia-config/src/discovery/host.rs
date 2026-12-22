//! What kind of address a host or IP is, as `hostClassification.ts` and
//! `startupAccess.ts` tell them apart.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

fn normalized(host: &str) -> String {
    let lower = host.to_lowercase();
    let lower = lower.strip_prefix('[').unwrap_or(&lower);
    let lower = lower.strip_suffix(']').unwrap_or(lower);
    lower.trim_end_matches('.').to_owned()
}

/// `0.0.0.0` or `::`: every address of the machine.
#[must_use]
pub fn is_wildcard(host: &str) -> bool {
    matches!(host, "0.0.0.0" | "::" | "[::]")
}

/// A bind address that only this machine reaches; none means `127.0.0.1`
/// (`isLoopbackHost`).
#[must_use]
pub fn is_loopback_bind(host: Option<&str>) -> bool {
    match host {
        None | Some("") => true,
        Some(host) => matches!(host, "localhost" | "::1" | "[::1]") || host.starts_with("127."),
    }
}

/// `isLocalLoopbackHost`.
#[must_use]
pub fn is_local_loopback(host: &str) -> bool {
    let host = normalized(host);
    host == "localhost"
        || host == "::1"
        || host
            .parse::<Ipv4Addr>()
            .is_ok_and(|address| address.octets()[0] == 127)
}

/// A MagicDNS name or `fd7a:115c:a1e0::/48`. An address in `100.64.0.0/10`
/// alone does not say that Tailscale carries it.
#[must_use]
pub fn is_tailnet(host: &str) -> bool {
    let host = normalized(host);
    host.ends_with(".ts.net")
        || host
            .parse::<Ipv6Addr>()
            .is_ok_and(|address| address.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0])
}

/// Loopback or a private range of IPv4 (LAN, tailnet, CGNAT), also written in
/// its IPv6 form; not link-local (`isPrivateNetworkAddress`).
#[must_use]
pub fn is_private_address(address: IpAddr) -> bool {
    let IpAddr::V4(address) = address.to_canonical() else {
        return false;
    };
    let [first, second, ..] = address.octets();
    !address.is_link_local()
        && match first {
            0 | 10 | 127 => true,
            100 => (64..=127).contains(&second),
            172 => (16..=31).contains(&second),
            192 => second == 168,
            198 => (18..=19).contains(&second),
            _ => false,
        }
}

/// `isTailscaleIpv4Address`: `100.64.0.0/10`.
#[must_use]
pub fn is_shared_address(address: &str) -> bool {
    address
        .parse::<Ipv4Addr>()
        .is_ok_and(|address| matches!(address.octets(), [100, 64..=127, ..]))
}

/// Container, VM and Kubernetes networks have private addresses only this
/// machine reaches. Docker's bridges are `br-` and 12 hex digits; a host
/// bridge such as `br0` or `vmbr0` carries the LAN address.
#[must_use]
pub fn is_virtual_interface(name: &str, linux: bool) -> bool {
    const PREFIXES: [&str; 14] = [
        "docker",
        "veth",
        "virbr",
        "vmnet",
        "vboxnet",
        "vEthernet",
        "podman",
        "cni",
        "flannel",
        "cali",
        "tunl",
        "kube-ipvs",
        "lxcbr",
        "lxdbr",
    ];
    // The host sides of systemd-nspawn's and NixOS's containers.
    const LINUX_PREFIXES: [&str; 3] = ["ve-", "vb-", "vz-"];
    let docker = name.strip_prefix("br-").is_some_and(|id| {
        id.len() == 12 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    });
    // macOS names a virtual machine's bridge `bridge100` and up.
    let vm = name.strip_prefix("bridge").is_some_and(|rest| {
        let mut digits = rest.bytes();
        matches!(digits.next(), Some(b'1'..=b'9'))
            && digits.next().is_some_and(|b| b.is_ascii_digit())
            && digits.next().is_some_and(|b| b.is_ascii_digit())
    });
    docker
        || vm
        || PREFIXES.iter().any(|prefix| name.starts_with(prefix))
        || linux && LINUX_PREFIXES.iter().any(|prefix| name.starts_with(prefix))
}

#[must_use]
pub fn for_url(host: &str) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_owned()
    }
}
