//! Whether a configured SSH host is this very machine
//! (`localSshDeviceHost.ts`), whose devices are already listed as local ones.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::Duration;

use futures_util::stream::{self, StreamExt as _};
use serde_json::Value;
use talia_contracts::SshDeviceHostConfig;

use crate::env::HostEnv;

use super::command::{Run, Target, run};

/// Whether an address is one of this machine's.
pub(crate) type LocalAddresses = Arc<dyn Fn(IpAddr) -> bool + Send + Sync>;

/// An address is this machine's when a socket can be bound to it. Where any
/// address can be bound (`ip_nonlocal_bind`) that says nothing, so none counts
/// but the loopback ones. A link-local address can only be bound with its
/// interface, which `ssh` does not name, so it is looked for among the
/// interfaces' addresses, as upstream looks for every one.
pub(crate) fn assigned_here(address: IpAddr) -> bool {
    let broadcast = matches!(address, IpAddr::V4(one) if one.is_broadcast());
    if address.is_unspecified() || address.is_multicast() || broadcast {
        return false;
    }
    if let IpAddr::V6(six) = address
        && six.is_unicast_link_local()
    {
        return listed(six);
    }
    let binds = |address| UdpSocket::bind(SocketAddr::new(address, 0)).is_ok();
    // An address set aside for documentation, which no machine has.
    binds(address) && !binds(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)))
}

/// Whether an interface of this machine has the address.
fn listed(address: Ipv6Addr) -> bool {
    nix::ifaddrs::getifaddrs().is_ok_and(|interfaces| {
        interfaces
            .filter_map(|one| Some(one.address?.as_sockaddr_in6()?.ip()))
            .any(|one| one == address)
    })
}

/// IPv4-mapped IPv6 as the IPv4 address it is.
fn plain(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V6(six) => six.to_ipv4_mapped().map_or(address, IpAddr::V4),
        IpAddr::V4(_) => address,
    }
}

async fn addresses(hostname: &str) -> Vec<IpAddr> {
    if let Ok(address) = hostname.parse() {
        return vec![address];
    }
    let lookup = tokio::net::lookup_host((hostname, 0));
    match tokio::time::timeout(Duration::from_secs(2), lookup).await {
        Ok(Ok(found)) => found.map(|one| one.ip()).collect(),
        _ => Vec::new(),
    }
}

pub(crate) async fn is_this_machine(
    env: &HostEnv,
    here: &LocalAddresses,
    config: &SshDeviceHostConfig,
) -> bool {
    let Some(target) = Target::of(config) else {
        return false;
    };
    let mut request = Run::new(Duration::from_secs(5));
    request.options = std::iter::once("-G".to_owned())
        .chain(target.identity_args())
        .collect();
    let Ok(printed) = run(env, &target, request).await else {
        return false;
    };
    let settings: HashMap<&str, &str> = printed
        .lines()
        .filter_map(|line| line.split_once(' '))
        .map(|(key, value)| (key, value.trim()))
        .collect();
    // A forwarded port or a proxy on this machine can lead to another one.
    let proxied = ["proxycommand", "proxyjump"]
        .iter()
        .any(|key| settings.get(key).is_some_and(|value| *value != "none"));
    if settings.get("port") != Some(&"22") || proxied {
        return false;
    }
    let Some(hostname) = settings.get("hostname") else {
        return false;
    };
    let hostname = hostname.strip_prefix('[').unwrap_or(hostname);
    let hostname = hostname.strip_suffix(']').unwrap_or(hostname);
    // An address with a zone is another machine's to upstream.
    if hostname.is_empty() || hostname.contains('%') {
        return false;
    }
    let found = addresses(hostname).await;
    !found.is_empty()
        && found
            .into_iter()
            .map(plain)
            .all(|address| address.is_loopback() || here(address))
}

/// `remoteSshDeviceHosts` over hosts as a client sent them: those that are
/// another machine, in their order. One that cannot be read is kept, for the
/// settings to refuse.
pub(crate) async fn other_machines(
    env: &HostEnv,
    here: &LocalAddresses,
    hosts: Vec<Value>,
) -> Vec<Value> {
    let checks: Vec<_> = hosts
        .into_iter()
        .map(|host| {
            let (env, here) = (env.clone(), here.clone());
            async move {
                let local = match serde_json::from_value(host.clone()) {
                    Ok(config) => is_this_machine(&env, &here, &config).await,
                    Err(_) => false,
                };
                (!local).then_some(host)
            }
        })
        .collect();
    let kept = stream::iter(checks).buffered(4);
    kept.filter_map(std::future::ready).collect().await
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::net::IpAddr;
    use std::os::unix::fs::PermissionsExt as _;
    use std::sync::Arc;

    use serde_json::{Value, json};

    use super::{LocalAddresses, assigned_here, is_this_machine, other_machines};
    use crate::env::{HostEnv, Os};

    /// Upstream's answers for the same `ssh -G` output and the same
    /// interfaces.
    #[tokio::test]
    async fn a_host_is_this_machine_when_upstream_says_so() -> anyhow::Result<()> {
        let expected: Value = serde_json::from_str(include_str!("../../tests/expected/ssh.json"))?;
        let config = serde_json::from_value(expected["config"].clone())?;
        let here: LocalAddresses = Arc::new(|address: IpAddr| {
            [
                "127.0.0.1",
                "::1",
                "192.168.1.20",
                "fe80::1",
                "2001:db8::20",
            ]
            .iter()
            .any(|one| one.parse() == Ok(address))
        });
        for case in expected["locals"].as_array().into_iter().flatten() {
            let dir = tempfile::tempdir()?;
            let script = format!(
                "#!/bin/sh\nprintf '%s' '{}'\nexit {}\n",
                case["output"].as_str().unwrap_or_default(),
                case["code"]
            );
            let program = dir.path().join("ssh.tmp");
            std::fs::write(&program, script)?;
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))?;
            std::fs::rename(program, dir.path().join("ssh"))?;
            let env = HostEnv {
                os: Os::Linux,
                vars: BTreeMap::from([("PATH".into(), dir.path().into())]),
                cwd: dir.path().to_owned(),
            };
            assert_eq!(
                is_this_machine(&env, &here, &config).await,
                case["local"].as_bool().unwrap_or_default(),
                "{}",
                case["name"]
            );
        }
        Ok(())
    }

    /// What is saved: a host that is this machine is dropped, one that cannot
    /// be reached is kept.
    #[tokio::test]
    async fn only_other_machines_are_kept() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        // The last argument is the host.
        let script = "#!/bin/sh\nfor last; do :; done\n\
            case $last in\n\
            me) printf 'hostname 127.0.0.1\\nport 22\\n' ;;\n\
            broken) exit 255 ;;\n\
            *) printf 'hostname 192.0.2.7\\nport 22\\n' ;;\n\
            esac\n";
        let program = dir.path().join("ssh.tmp");
        std::fs::write(&program, script)?;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))?;
        std::fs::rename(program, dir.path().join("ssh"))?;
        let env = HostEnv {
            os: Os::Linux,
            vars: BTreeMap::from([("PATH".into(), dir.path().into())]),
            cwd: dir.path().to_owned(),
        };
        let here: LocalAddresses = Arc::new(assigned_here);
        let host = |id: &str| json!({ "kind": "ssh", "id": id, "label": id, "target": id });
        let unread = json!({ "not": "a host" });
        let saved = vec![host("me"), host("far"), unread.clone(), host("broken")];
        let kept = other_machines(&env, &here, saved).await;
        assert_eq!(kept, [host("far"), unread, host("broken")]);
        Ok(())
    }

    #[test]
    fn only_an_address_of_this_machine_counts() {
        assert!(assigned_here([127, 0, 0, 1].into()));
        for other in [[0, 0, 0, 0], [192, 0, 2, 7], [224, 0, 0, 1], [255; 4]] {
            assert!(!assigned_here(other.into()), "{other:?}");
        }
    }
}
