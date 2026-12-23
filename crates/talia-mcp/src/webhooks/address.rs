//! Where a webhook may go: `mcp/McpWebhookTransport.ts`. A public address,
//! checked before every request and again on the very addresses the client is
//! about to connect to, so that a name that answers differently the second
//! time reaches nothing private.

use std::collections::HashSet;
use std::io;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::time::Duration;

use talia_net::Lookup;
use talia_prims::{Clock, timeout};
use url::{Host, Url};

/// Hosts that may be private or plain `http:`, comma separated, for a receiver
/// on this machine. Unset allows none.
pub(crate) const ALLOWED_HOSTS: &str = "T3CODE_MCP_WEBHOOK_ALLOWED_HOSTS";

/// How long a name has to be found before it counts as not found.
const RESOLVING: Duration = Duration::from_secs(5);

/// The IANA special-purpose ranges that are not globally reachable.
const NOT_GLOBAL_V4: [([u8; 4], u32); 15] = [
    ([0, 0, 0, 0], 8),
    ([10, 0, 0, 0], 8),
    ([100, 64, 0, 0], 10),
    ([127, 0, 0, 0], 8),
    ([169, 254, 0, 0], 16),
    ([172, 16, 0, 0], 12),
    ([192, 0, 0, 0], 24),
    ([192, 0, 2, 0], 24),
    ([192, 88, 99, 0], 24),
    ([192, 168, 0, 0], 16),
    ([198, 18, 0, 0], 15),
    ([198, 51, 100, 0], 24),
    ([203, 0, 113, 0], 24),
    ([224, 0, 0, 0], 4),
    ([240, 0, 0, 0], 4),
];

/// The same within global unicast (`2000::/3`), outside of which no IPv6
/// address is public: every form that holds an IPv4 address is outside it.
const NOT_GLOBAL_V6: [(u128, u32); 4] = [
    (0x2001 << 112, 23),
    (0x2001_0db8 << 96, 32),
    (0x2002 << 112, 16),
    (0x3fff << 112, 20),
];

pub(crate) fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => {
            let bits = u32::from(address);
            !NOT_GLOBAL_V4.iter().any(|&(network, length)| {
                (bits ^ u32::from(Ipv4Addr::from(network))) >> (32 - length) == 0
            })
        }
        IpAddr::V6(address) => {
            let bits = u128::from(address);
            bits >> 125 == 1
                && !NOT_GLOBAL_V6
                    .iter()
                    .any(|&(network, length)| (bits ^ network) >> (128 - length) == 0)
        }
    }
}

/// Whether a name stands for something, and for public addresses only.
fn all_public(addresses: &[IpAddr]) -> bool {
    !addresses.is_empty() && addresses.iter().all(|address| is_public(*address))
}

/// The host without the brackets of an IPv6 address, lowercased.
fn host_of(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default();
    let bare = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'));
    bare.unwrap_or(host).to_lowercase()
}

/// The addresses as this machine's resolver gives them.
pub(crate) fn system_lookup() -> Lookup {
    Arc::new(|name| {
        Box::pin(async move {
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            Ok(found.map(|address| address.ip()).collect())
        })
    })
}

pub(crate) struct Guard {
    allowed: Arc<HashSet<String>>,
    lookup: Lookup,
}

impl Guard {
    /// `listed` is the value of [`ALLOWED_HOSTS`].
    pub(crate) fn new(listed: Option<&str>, lookup: Lookup) -> Self {
        let allowed = listed.unwrap_or_default().split(',');
        let allowed = allowed
            .map(|host| talia_prims::js::trim(host).to_lowercase())
            .filter(|host| !host.is_empty());
        Self {
            allowed: Arc::new(allowed.collect()),
            lookup,
        }
    }

    /// The operator named this host: it may be private and plain `http:`.
    pub(crate) fn allows(&self, url: &Url) -> bool {
        self.allowed.contains(&host_of(url))
    }

    /// Whether a request to `url` may be made now.
    pub(crate) async fn admits(&self, url: &Url, clock: &dyn Clock) -> bool {
        if self.allows(url) {
            return true;
        }
        let addresses = match url.host() {
            Some(Host::Ipv4(address)) => vec![address.into()],
            Some(Host::Ipv6(address)) => vec![address.into()],
            Some(Host::Domain(name)) => {
                let found = (self.lookup)(name.to_owned());
                match timeout(clock, RESOLVING, found).await {
                    Some(Ok(found)) => found,
                    _ => return false,
                }
            }
            None => return false,
        };
        all_public(&addresses)
    }

    /// The lookup the client connects with: the same check, on the addresses
    /// it is about to use. An address written in the URL is not looked up,
    /// and `admits` has seen it.
    pub(crate) fn checked_lookup(&self) -> Lookup {
        let (allowed, lookup) = (Arc::clone(&self.allowed), Arc::clone(&self.lookup));
        Arc::new(move |name| {
            let allowed = allowed.contains(&name.to_lowercase());
            let found = lookup(name);
            Box::pin(async move {
                let found = found.await?;
                if allowed || all_public(&found) {
                    Ok(found)
                } else {
                    let why = "not a public address";
                    Err(io::Error::new(io::ErrorKind::ConnectionRefused, why))
                }
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use talia_prims::ManualClock;

    use super::*;

    fn answering(addresses: &'static [&'static str]) -> Lookup {
        Arc::new(move |_| {
            Box::pin(async move { Ok(addresses.iter().map(|a| a.parse().unwrap()).collect()) })
        })
    }

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn only_addresses_of_the_open_internet_are_public() {
        for address in [
            "8.8.8.8",
            "1.1.1.1",
            "100.63.255.255",
            "100.128.0.0",
            "172.32.0.0",
            "192.0.1.1",
            "198.20.0.0",
            "223.255.255.255",
            "2606:4700:4700::1111",
            "2001:200::1",
            "3fff:1000::1",
        ] {
            assert!(is_public(address.parse().unwrap()), "{address}");
        }
        for address in [
            "0.0.0.0",
            "10.1.2.3",
            "100.64.0.1",
            "100.127.255.255",
            "127.0.0.1",
            "127.255.255.254",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.1",
            "192.0.2.1",
            "192.88.99.1",
            "192.168.1.1",
            "198.18.0.1",
            "198.19.255.255",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:8.8.8.8",
            "64:ff9b::808:808",
            "fc00::1",
            "fd00::1",
            "fe80::1",
            "ff02::1",
            "2001::1",
            "2001:1ff::1",
            "2001:db8::1",
            "2002:7f00:1::1",
            "3fff::1",
            "4000::1",
        ] {
            assert!(!is_public(address.parse().unwrap()), "{address}");
        }
    }

    #[tokio::test]
    async fn a_name_is_judged_by_every_address_it_has() {
        let clock = ManualClock::default();
        let admits = async |addresses: &'static [&'static str]| {
            let guard = Guard::new(None, answering(addresses));
            guard.admits(&url("https://hooks.example/x"), &clock).await
        };
        assert!(admits(&["8.8.8.8"]).await);
        assert!(!admits(&[]).await);
        assert!(!admits(&["10.0.0.1"]).await);
        assert!(!admits(&["8.8.8.8", "169.254.169.254"]).await);
        assert!(!admits(&["::ffff:10.0.0.1"]).await);
        let failing: Lookup =
            Arc::new(|_| Box::pin(async { Err(io::Error::other("no such host")) }));
        let guard = Guard::new(None, failing);
        assert!(!guard.admits(&url("https://hooks.example"), &clock).await);
    }

    #[tokio::test]
    async fn a_resolver_that_says_nothing_counts_as_no_address() {
        let clock = ManualClock::default();
        let silent: Lookup = Arc::new(|_| Box::pin(std::future::pending()));
        let guard = Guard::new(None, silent);
        let to = url("https://hooks.example");
        let mut admitted = std::pin::pin!(guard.admits(&to, &clock));
        assert!(futures_util::poll!(&mut admitted).is_pending());
        clock.advance(Duration::from_secs(5)).await;
        assert!(!admitted.await);
    }

    /// The name has a public address when it is checked and this machine's
    /// when the client connects.
    #[tokio::test]
    async fn a_name_that_changes_its_answer_is_refused_again_on_connecting() {
        let asked = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&asked);
        let rebinding: Lookup = Arc::new(move |_| {
            let first = count.fetch_add(1, Ordering::SeqCst) == 0;
            let address = if first { "8.8.8.8" } else { "127.0.0.1" };
            Box::pin(async move { Ok(vec![address.parse().unwrap()]) })
        });
        let guard = Guard::new(None, rebinding);
        let clock = ManualClock::default();
        assert!(guard.admits(&url("https://hooks.example"), &clock).await);
        let connecting = (guard.checked_lookup())("hooks.example".to_owned());
        let refused = connecting.await.expect_err("this machine");
        assert_eq!(refused.kind(), io::ErrorKind::ConnectionRefused);
        assert_eq!(asked.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_host_the_operator_names_may_be_private_and_plain() {
        let guard = Guard::new(Some(" LocalHost ,, ::1"), answering(&["127.0.0.1"]));
        let clock = ManualClock::default();
        for allowed in [
            "http://localhost:1/x",
            "https://LOCALHOST",
            "http://[::1]:2",
        ] {
            assert!(guard.allows(&url(allowed)), "{allowed}");
            assert!(guard.admits(&url(allowed), &clock).await, "{allowed}");
        }
        assert!(!guard.admits(&url("https://127.0.0.1"), &clock).await);
        assert!(!guard.admits(&url("https://a.localhost"), &clock).await);
        let connecting = (guard.checked_lookup())("localhost".to_owned());
        assert!(connecting.await.is_ok());
        assert!(!Guard::new(Some(" , "), answering(&[])).allows(&url("http://x")));
    }
}
