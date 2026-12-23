//! The network interfaces as Node's `os.networkInterfaces()` lists them: those
//! that are up and running, in the order of their first address.

use std::net::IpAddr;

use nix::ifaddrs::getifaddrs;
use nix::net::if_::InterfaceFlags;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Interface {
    pub name: String,
    pub addresses: Vec<IpAddr>,
    /// Zeros where there is no link layer: loopback, and tunnels such as
    /// WireGuard and Tailscale.
    pub mac: [u8; 6],
    pub internal: bool,
}

/// Empty when the system does not say.
#[must_use]
pub fn of_this_machine() -> Vec<Interface> {
    let Ok(entries) = getifaddrs() else {
        return Vec::new();
    };
    let mut interfaces: Vec<Interface> = Vec::new();
    let mut macs: Vec<(String, [u8; 6])> = Vec::new();
    for entry in entries {
        let up = InterfaceFlags::IFF_UP | InterfaceFlags::IFF_RUNNING;
        if !entry.flags.contains(up) {
            continue;
        }
        let Some(address) = entry.address else {
            continue;
        };
        if let Some(mac) = address.as_link_addr().and_then(|link| link.addr()) {
            macs.push((entry.interface_name, mac));
            continue;
        }
        let ip = if let Some(v4) = address.as_sockaddr_in() {
            IpAddr::V4(v4.ip())
        } else if let Some(v6) = address.as_sockaddr_in6() {
            IpAddr::V6(v6.ip())
        } else {
            continue;
        };
        match interfaces
            .iter_mut()
            .find(|interface| interface.name == entry.interface_name)
        {
            Some(interface) => interface.addresses.push(ip),
            None => interfaces.push(Interface {
                name: entry.interface_name,
                addresses: vec![ip],
                mac: [0; 6],
                internal: entry.flags.contains(InterfaceFlags::IFF_LOOPBACK),
            }),
        }
    }
    for interface in &mut interfaces {
        if let Some((_, mac)) = macs.iter().find(|(name, _)| *name == interface.name) {
            interface.mac = *mac;
        }
    }
    interfaces
}
