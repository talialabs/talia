//! Which cookies go into a store of ours, and as what. Chromium says so for upstream, whose store it
//! is. The stores here do not: on a Mac a cookie is taken and sent that no browser would take, and on
//! Linux one is dropped without a word. So it is decided here, the same for both.

use std::net::IpAddr;

use super::{Cookie, Jar, SameSite};

/// What Chromium keeps a cookie for at most, in seconds.
const LONGEST: f64 = 400.0 * 24.0 * 60.0 * 60.0;
/// Of a name and its value together, in bytes.
const LARGEST: usize = 4096;
/// Of the sites of which something was left out only so many are said.
const MOST_HOSTS: usize = 20;

/// What a store is given, and what was left out until then.
#[derive(Debug, Default)]
pub struct Writable {
    pub cookies: Vec<Cookie>,
    pub count: Count,
}

/// Counts an import, without what the cookies hold.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Count {
    /// The site of each cookie that the store was given.
    hosts: Vec<String>,
    skipped: usize,
    skipped_hosts: Vec<String>,
}

/// What became of the cookies of a profile.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Imported {
    pub imported: usize,
    pub skipped: usize,
    /// Sites of which some were skipped: each once, and not more than 20.
    pub skipped_hosts: Vec<String>,
}

impl Count {
    fn skips(&mut self, host: String) {
        self.skipped += 1;
        if !self.skipped_hosts.contains(&host) {
            self.skipped_hosts.push(host);
        }
    }

    /// Once the store has taken them, but for those at `refused`.
    #[must_use]
    pub fn after(mut self, refused: &[usize]) -> Imported {
        let mut imported = 0;
        for (at, host) in std::mem::take(&mut self.hosts).into_iter().enumerate() {
            if refused.contains(&at) {
                self.skips(host);
            } else {
                imported += 1;
            }
        }
        self.skipped_hosts.truncate(MOST_HOSTS);
        Imported {
            imported,
            skipped: self.skipped,
            skipped_hosts: self.skipped_hosts,
        }
    }
}

impl Jar {
    /// Those that a browser would take at `now`, in seconds since 1970. A Mac makes no cookie without
    /// a name, so not every store `takes_nameless` ones.
    #[must_use]
    pub fn writable(self, now: f64, takes_nameless: bool) -> Writable {
        let mut all = Writable {
            count: Count {
                hosts: Vec::new(),
                skipped: self.unreadable,
                skipped_hosts: self.unreadable_hosts,
            },
            ..Writable::default()
        };
        for cookie in self.cookies {
            let host = cookie.host.clone();
            match taken(cookie, now, takes_nameless) {
                Some(cookie) => {
                    all.count.hosts.push(host);
                    all.cookies.push(cookie);
                }
                None => all.count.skips(host),
            }
        }
        all
    }
}

fn has_control(words: &str) -> bool {
    words.chars().any(|one| one.is_control() && one != '\t')
}

/// `CanonicalCookie::CreateSanitizedCookie`, as far as a cookie that a browser had can go wrong.
fn taken(mut cookie: Cookie, now: f64, takes_nameless: bool) -> Option<Cookie> {
    let (name, value) = (&cookie.name, &cookie.value);
    let is_plain = |words: &str| !has_control(words) && !words.contains(';');
    let is_host = !cookie.host.is_empty()
        && (cookie.host.bytes())
            .all(|byte| byte.is_ascii_alphanumeric() || b"-._:[]".contains(&byte));
    if !is_host
        || !is_plain(name)
        || !is_plain(value)
        || !is_plain(&cookie.path)
        || name.contains('=')
        || name.len() + value.len() > LARGEST
    {
        return None;
    }
    // Without a name, its value must not be read as a cookie that has one.
    if name.is_empty()
        && (!takes_nameless || value.is_empty() || value.contains('=') || prefix(value).is_some())
    {
        return None;
    }
    if cookie.path.is_empty() {
        cookie.path.push('/');
    }
    if !cookie.path.starts_with('/') {
        return None;
    }
    cookie.host.make_ascii_lowercase();
    // A number has no sub-domains, and no site is above all others.
    let number = cookie.host.trim_start_matches('[').trim_end_matches(']');
    if number.parse::<IpAddr>().is_ok() || !cookie.host.contains('.') {
        cookie.is_for_domain = false;
    }
    match prefix(&cookie.name) {
        Some(Prefix::Secure) if !cookie.secure => return None,
        Some(Prefix::Host) if !cookie.secure || cookie.is_for_domain || cookie.path != "/" => {
            return None;
        }
        _ => {}
    }
    match cookie.same_site {
        SameSite::None if !cookie.secure => return None,
        // To Chromium that is the same. To the engines here it is as good as none.
        SameSite::Unspecified => cookie.same_site = SameSite::Lax,
        _ => {}
    }
    if let Some(expires) = &mut cookie.expires {
        // Also what is no number.
        if (*expires).partial_cmp(&now) != Some(std::cmp::Ordering::Greater) {
            return None;
        }
        *expires = expires.min(now + LONGEST);
    }
    Some(cookie)
}

enum Prefix {
    Secure,
    Host,
}

fn prefix(name: &str) -> Option<Prefix> {
    let begins = |with: &str| {
        let begin = name.get(..with.len());
        begin.is_some_and(|begin| begin.eq_ignore_ascii_case(with))
    };
    if begins("__Host-") {
        Some(Prefix::Host)
    } else {
        begins("__Secure-").then_some(Prefix::Secure)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: f64 = 1_800_000_000.0;

    fn plain(name: &str) -> Cookie {
        Cookie {
            host: "shop.test".to_owned(),
            is_for_domain: false,
            name: name.to_owned(),
            value: "v".to_owned(),
            path: "/".to_owned(),
            secure: false,
            http_only: false,
            expires: Some(NOW + 60.0),
            same_site: SameSite::Lax,
        }
    }

    fn becomes(change: impl FnOnce(&mut Cookie)) -> Option<Cookie> {
        let mut cookie = plain("a");
        change(&mut cookie);
        taken(cookie, NOW, true)
    }

    #[test]
    fn what_no_browser_would_take_is_left_out() {
        assert!(becomes(|_| {}) == Some(plain("a")));
        let wrong: [fn(&mut Cookie); 20] = [
            |one| one.host.clear(),
            |one| one.host = "shop.test/x".to_owned(),
            |one| one.name = "a;b".to_owned(),
            |one| one.name = "a=b".to_owned(),
            |one| one.value = "v; b=c".to_owned(),
            |one| one.value = "v\r\nx".to_owned(),
            |one| one.value = "v".repeat(LARGEST),
            |one| one.path = "in".to_owned(),
            |one| one.name = "__Secure-a".to_owned(),
            |one| one.name = "__Host-a".to_owned(),
            |one| one.name = "__host-a".to_owned(),
            |one| (one.name, one.secure, one.path) = ("__Host-a".into(), true, "/in".into()),
            |one| (one.name, one.secure, one.is_for_domain) = ("__Host-a".into(), true, true),
            |one| one.same_site = SameSite::None,
            |one| one.expires = Some(NOW),
            |one| one.expires = Some(NOW - 1.0),
            |one| one.expires = Some(f64::NAN),
            |one| (one.name, one.value) = (String::new(), String::new()),
            |one| (one.name, one.value) = (String::new(), "b=c".into()),
            |one| (one.name, one.value) = (String::new(), "__Host-b".into()),
        ];
        for (at, change) in wrong.into_iter().enumerate() {
            assert!(becomes(change).is_none(), "{at}");
        }
        let right: [fn(&mut Cookie); 5] = [
            |one| (one.name, one.secure) = ("__Secure-a".into(), true),
            |one| (one.name, one.secure) = ("__Host-a".into(), true),
            |one| (one.same_site, one.secure) = (SameSite::None, true),
            |one| one.value = "\"a, b\" grün".to_owned(),
            |one| one.expires = None,
        ];
        for (at, change) in right.into_iter().enumerate() {
            assert!(becomes(change).is_some(), "{at}");
        }
    }

    #[test]
    fn what_is_taken_is_as_chromium_has_it() {
        let is = |change: fn(&mut Cookie)| becomes(change).unwrap();
        // Never sent more widely than there.
        let unsaid = is(|one| one.same_site = SameSite::Unspecified);
        assert_eq!(unsaid.same_site, SameSite::Lax);
        let far = is(|one| one.expires = Some(NOW + 2.0 * LONGEST));
        assert_eq!(far.expires, Some(NOW + LONGEST));
        assert_eq!(is(|one| one.path.clear()).path, "/");
        for host in ["127.0.0.1", "[::1]", "test", "localhost"] {
            let mut cookie = plain("a");
            (cookie.host, cookie.is_for_domain) = (host.to_owned(), true);
            let cookie = taken(cookie, NOW, true).unwrap();
            assert!(!cookie.is_for_domain, "{host}");
        }
        assert!(is(|one| one.is_for_domain = true).is_for_domain);
        let mut nameless = plain("");
        nameless.value = "v".to_owned();
        assert!(taken(nameless.clone(), NOW, true).is_some());
        assert!(taken(nameless, NOW, false).is_none());
    }

    #[test]
    fn what_is_left_out_is_counted_with_its_site() {
        let at = |host: &str, name: &str| {
            let mut cookie = plain(name);
            cookie.host = host.to_owned();
            cookie
        };
        let jar = Jar {
            cookies: vec![
                at("a.test", "a"),
                at("b.test", "__Host-a"),
                at("c.test", "a"),
                at("c.test", "b"),
            ],
            unreadable: 3,
            unreadable_hosts: vec!["z.test".to_owned(), "b.test".to_owned()],
        };
        let writable = jar.writable(NOW, true);
        assert_eq!(writable.cookies.len(), 3);
        let imported = writable.count.after(&[1]);
        assert_eq!((imported.imported, imported.skipped), (2, 5));
        assert_eq!(imported.skipped_hosts, ["z.test", "b.test", "c.test"]);
        // Not more sites than upstream gives.
        let many = Jar {
            unreadable: 30,
            unreadable_hosts: (0..30).map(|one| format!("{one}.test")).collect(),
            ..Jar::default()
        };
        let imported = many.writable(NOW, true).count.after(&[]);
        assert_eq!((imported.skipped, imported.skipped_hosts.len()), (30, 20));
    }
}
