//! `isPublicFaviconHost`: whose icon may be asked of a service on the internet. A name or address
//! that only means something on this network is never told to it.

use std::net::{Ipv4Addr, Ipv6Addr};

use crate::places::actions::address::is_private;

const PRIVATE_TLDS: [&str; 12] = [
    "alt",
    "corp",
    "example",
    "home",
    "internal",
    "intranet",
    "invalid",
    "lan",
    "localdomain",
    "onion",
    "private",
    "test",
];
const INTERNAL_LABELS: [&str; 3] = ["corp", "internal", "intranet"];

fn special_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    matches!(a, 0 | 10 | 127)
        || (a == 100 && (64..=127).contains(&b))
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || (a == 169 && b == 254)
        || (a == 198 && (18..=19).contains(&b))
        || a >= 224
        || (a == 192 && b == 0 && (c == 0 || c == 2))
        || (a == 192 && b == 88 && c == 99)
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
}

fn starts(address: [u16; 8], prefix: &[u16], length: u32) -> bool {
    let bits = address
        .iter()
        .fold(0u128, |all, part| (all << 16) | u128::from(*part));
    let mut wanted = [0u16; 8];
    wanted[..prefix.len()].copy_from_slice(prefix);
    let wanted = wanted
        .iter()
        .fold(0u128, |all, part| (all << 16) | u128::from(*part));
    (bits ^ wanted) >> (128 - length) == 0
}

fn public_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    if starts(s, &[0x64, 0xff9b], 96) {
        let [a, b] = s[6].to_be_bytes();
        let [c, d] = s[7].to_be_bytes();
        return !special_v4(Ipv4Addr::new(a, b, c, d));
    }
    if s[0] & 0xe000 != 0x2000 {
        return false;
    }
    if starts(s, &[0x2001], 23) {
        return (s[1] == 1 && s[2..7].iter().all(|part| *part == 0) && (1..=3).contains(&s[7]))
            || starts(s, &[0x2001, 3], 32)
            || starts(s, &[0x2001, 4, 0x112], 48)
            || starts(s, &[0x2001, 0x20], 28)
            || starts(s, &[0x2001, 0x30], 28);
    }
    !(starts(s, &[0x2001, 0x0db8], 32)
        || starts(s, &[0x2002], 16)
        || (s[0] == 0x3fff && s[1] & 0xf000 == 0))
}

/// Whether the icon of `host` may be asked of a public service.
#[must_use]
pub fn public_host(host: &str) -> bool {
    // One trailing dot is valid; more can hide an old form of a numeric address.
    if host.ends_with("..") {
        return false;
    }
    let host = host.to_lowercase();
    let host = host.strip_prefix('[').unwrap_or(&host);
    let host = host.strip_suffix(']').unwrap_or(host);
    let host = host.trim_end_matches('.');
    if is_private(host)
        || PRIVATE_TLDS.iter().any(|tld| {
            host == *tld
                || host
                    .strip_suffix(tld)
                    .is_some_and(|rest| rest.ends_with('.'))
        })
        || host
            .split('.')
            .any(|label| INTERNAL_LABELS.contains(&label))
    {
        return false;
    }
    let mapped = host
        .parse::<Ipv6Addr>()
        .ok()
        .and_then(|ip| ip.to_ipv4_mapped());
    if let Some(ip) = host.parse::<Ipv4Addr>().ok().or(mapped) {
        return !special_v4(ip);
    }
    !host.contains(':') || host.parse::<Ipv6Addr>().is_ok_and(public_v6)
}
