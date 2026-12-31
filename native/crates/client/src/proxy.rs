//! The proxy of this computer: which one leads to an address outside, and the way through it. The web
//! app has this from its browser, which follows the system's settings.
//!
//! On Linux the desktop is asked for the address (the portal `ProxyResolver`, which knows the settings
//! of GNOME and KDE and runs their scripts), else the variables count that a shell has. A Mac is
//! asked for its settings; the script of one that has only that (PAC) is not run, and such a computer
//! goes direct as before.
//!
//! Only what is encrypted goes through a proxy ([`crate::transport`]): it is told a name and a port and
//! sees nothing of what is said. This computer, those of its networks and Tailscale's are never
//! behind one ([`is_near`]).

use std::io;
use std::net::IpAddr;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::time::Instant;
use url::Url;

use crate::outside::percent_decoded;
use crate::transport::{is_at_home, is_tailscales};

/// How long the desktop may take to say it. Usually some milliseconds.
#[cfg(all(unix, not(target_os = "macos")))]
const ASKING: Duration = Duration::from_secs(1);
/// A system that did not say it is not asked again sooner.
const NOT_AGAIN: Duration = Duration::from_secs(10);
/// The head of a proxy's answer is not longer.
const LONGEST_HEAD: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Http,
    /// Its own connection is encrypted.
    Https,
    /// Version 5.
    Socks,
}

/// One proxy. No `Debug`: it holds a password.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Proxy {
    kind: Kind,
    pub(crate) host: String,
    pub(crate) port: u16,
    login: Option<(String, String)>,
}

/// One after the other is tried. None goes direct.
pub(crate) type Way = Option<Proxy>;

impl Proxy {
    /// As it stands in a variable, or as the system says it. None for one of a kind that is not spoken
    /// here.
    pub(crate) fn read(said: &str) -> Option<Self> {
        let said = said.trim();
        let url = if said.contains("://") {
            Url::parse(said)
        } else {
            Url::parse(&format!("http://{said}"))
        };
        let url = url.ok()?;
        let (kind, port) = match url.scheme() {
            "http" => (Kind::Http, 80),
            "https" => (Kind::Https, 443),
            "socks" | "socks5" | "socks5h" => (Kind::Socks, 1080),
            _ => return None,
        };
        let host = url.host_str().filter(|host| !host.is_empty())?;
        // One with a sign that should have been written in another way is taken as it stands.
        let plain = |word: &str| percent_decoded(word).unwrap_or_else(|| word.to_owned());
        let user = plain(url.username());
        let password = plain(url.password().unwrap_or_default());
        Some(Self {
            kind,
            host: host.trim_matches(['[', ']']).to_owned(),
            port: url.port().unwrap_or(port),
            login: (!user.is_empty()).then_some((user, password)),
        })
    }

    pub(crate) fn is_encrypted(&self) -> bool {
        self.kind == Kind::Https
    }

    /// Has the proxy at the other end of `line` lead on to this host and port. After that all that is
    /// written goes there.
    pub(crate) async fn leads_to<L>(&self, line: &mut L, host: &str, port: u16) -> io::Result<()>
    where
        L: AsyncRead + AsyncWrite + Unpin,
    {
        match self.kind {
            Kind::Http | Kind::Https => self.connects(line, host, port).await,
            Kind::Socks => self.relays(line, host, port).await,
        }
    }

    async fn connects<L>(&self, line: &mut L, host: &str, port: u16) -> io::Result<()>
    where
        L: AsyncRead + AsyncWrite + Unpin,
    {
        let at = if host.contains(':') {
            format!("[{host}]:{port}")
        } else {
            format!("{host}:{port}")
        };
        let mut asks = format!("CONNECT {at} HTTP/1.1\r\nHost: {at}\r\n");
        if let Some((user, password)) = &self.login {
            let login = BASE64_STANDARD.encode(format!("{user}:{password}"));
            asks.push_str("Proxy-Authorization: Basic ");
            asks.push_str(&login);
            asks.push_str("\r\n");
        }
        asks.push_str("\r\n");
        line.write_all(asks.as_bytes()).await?;
        line.flush().await?;
        let mut head = Vec::new();
        // One by one: what comes after the head is the other end's.
        while !head.ends_with(b"\r\n\r\n") {
            if head.len() == LONGEST_HEAD {
                return Err(refused("answers something else".to_owned()));
            }
            head.push(line.read_u8().await?);
        }
        let head = String::from_utf8_lossy(&head);
        let status = head.strip_prefix("HTTP/1.");
        let status = status.and_then(|rest| rest.split_whitespace().nth(1)?.parse::<u16>().ok());
        match status {
            Some(200..=299) => Ok(()),
            Some(407) => Err(refused("wants a name and a password".to_owned())),
            Some(status) => Err(refused(format!("does not lead there ({status})"))),
            None => Err(refused("answers something else".to_owned())),
        }
    }

    /// RFC 1928, and 1929 for the login.
    async fn relays<L>(&self, line: &mut L, host: &str, port: u16) -> io::Result<()>
    where
        L: AsyncRead + AsyncWrite + Unpin,
    {
        let too_long = |_| refused("cannot be told a name of this length".to_owned());
        let methods: &[u8] = match self.login {
            Some(_) => &[5, 2, 0, 2],
            None => &[5, 1, 0],
        };
        line.write_all(methods).await?;
        line.flush().await?;
        let mut chosen = [0; 2];
        line.read_exact(&mut chosen).await?;
        match (chosen, &self.login) {
            ([5, 0], _) => {}
            ([5, 2], Some((user, password))) => {
                let mut says = vec![1];
                for word in [user, password] {
                    says.push(u8::try_from(word.len()).map_err(too_long)?);
                    says.extend(word.as_bytes());
                }
                line.write_all(&says).await?;
                line.flush().await?;
                let mut taken = [0; 2];
                line.read_exact(&mut taken).await?;
                if taken[1] != 0 {
                    return Err(refused(
                        "does not take the name and the password".to_owned(),
                    ));
                }
            }
            ([5, _], _) => return Err(refused("wants a name and a password".to_owned())),
            _ => return Err(refused("answers something else".to_owned())),
        }
        let mut asks = vec![5, 1, 0];
        match host.parse::<IpAddr>() {
            Ok(IpAddr::V4(ip)) => {
                asks.push(1);
                asks.extend(ip.octets());
            }
            Ok(IpAddr::V6(ip)) => {
                asks.push(4);
                asks.extend(ip.octets());
            }
            Err(_) => {
                asks.extend([3, u8::try_from(host.len()).map_err(too_long)?]);
                asks.extend(host.as_bytes());
            }
        }
        asks.extend(port.to_be_bytes());
        line.write_all(&asks).await?;
        line.flush().await?;
        let mut answer = [0; 4];
        line.read_exact(&mut answer).await?;
        if answer[0] != 5 || answer[1] != 0 {
            return Err(refused(format!("does not lead there ({})", answer[1])));
        }
        // The address that it has for this, which is of no use.
        let rest = match answer[3] {
            1 => 4,
            4 => 16,
            3 => usize::from(line.read_u8().await?),
            _ => return Err(refused("answers something else".to_owned())),
        };
        let mut rest = vec![0; rest + 2];
        line.read_exact(&mut rest).await?;
        Ok(())
    }
}

fn refused(why: String) -> io::Error {
    io::Error::new(
        io::ErrorKind::ConnectionRefused,
        format!("The proxy that is set on this computer {why}."),
    )
}

/// Whether the name or number is one of this computer or of the networks it is in. A name without a dot
/// is only known at home.
pub(crate) fn is_near(host: &str) -> bool {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return is_near_number(ip);
    }
    let name = host.trim_end_matches('.').to_ascii_lowercase();
    !name.contains('.') || name.ends_with(".localhost") || name.ends_with(".local")
}

pub(crate) fn is_near_number(ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    ip.is_loopback() || ip.is_unspecified() || is_at_home(ip) || is_tailscales(ip)
}

/// The ways to this `https` or `wss` address that are set on this computer. None when nothing is.
pub(crate) async fn ways_to(host: &str, port: u16) -> Vec<Way> {
    if is_near(host) {
        return Vec::new();
    }
    let host = host.to_owned();
    let asked = tokio::task::spawn_blocking(move || {
        let of_the_system = system(&host, port);
        if of_the_system.iter().any(Option::is_some) {
            return of_the_system;
        }
        of_variables(|name| std::env::var(name).ok(), &host, port)
    });
    asked.await.unwrap_or_default()
}

/// What the variables say that shells and their programs go by.
fn of_variables(variable: impl Fn(&str) -> Option<String>, host: &str, port: u16) -> Vec<Way> {
    let either = |name: &str| {
        let said = variable(name).or_else(|| variable(&name.to_ascii_uppercase()));
        said.filter(|said| !said.trim().is_empty())
    };
    let Some(said) = either("https_proxy").or_else(|| either("all_proxy")) else {
        return Vec::new();
    };
    let but = either("no_proxy").unwrap_or_default();
    let mut but = but.split([',', ' ']).filter(|one| !one.is_empty());
    if but.any(|one| is_left_out(one, host, port)) {
        return Vec::new();
    }
    Proxy::read(&said).map(Some).into_iter().collect()
}

/// Whether an entry of `NO_PROXY` means this host: `example.org` and `.example.org` all under it too.
fn is_left_out(entry: &str, host: &str, port: u16) -> bool {
    if entry == "*" {
        return true;
    }
    let entry = match entry.rsplit_once(':') {
        Some((name, of)) if !name.contains(':') => {
            if of.parse::<u16>() != Ok(port) {
                return false;
            }
            name
        }
        _ => entry,
    };
    let name = entry.trim_start_matches('*').trim_start_matches('.');
    let (name, host) = (name.to_ascii_lowercase(), host.to_ascii_lowercase());
    let above = host.strip_suffix(name.as_str());
    !name.is_empty() && above.is_some_and(|above| above.is_empty() || above.ends_with('.'))
}

/// When the system was last asked in vain.
static IN_VAIN: Mutex<Option<Instant>> = Mutex::new(None);

/// What the system says, one after the other to be tried.
fn system(host: &str, port: u16) -> Vec<Way> {
    let mut in_vain = IN_VAIN.lock().unwrap_or_else(PoisonError::into_inner);
    if in_vain.is_some_and(|at| at.elapsed() < NOT_AGAIN) {
        return Vec::new();
    }
    let said = asks_the_system(host, port);
    *in_vain = said.is_none().then(Instant::now);
    said.unwrap_or_default()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn asks_the_system(host: &str, port: u16) -> Option<Vec<Way>> {
    let at = if host.contains(':') {
        format!("https://[{host}]:{port}/")
    } else {
        format!("https://{host}:{port}/")
    };
    let bus = rune_dbus::Connection::session_timeout(ASKING).ok()?;
    let said = bus.call::<_, Vec<String>>(
        Some("org.freedesktop.portal.Desktop"),
        "/org/freedesktop/portal/desktop",
        Some("org.freedesktop.portal.ProxyResolver"),
        "Lookup",
        &(at.as_str(),),
        ASKING,
    );
    Some(of_the_portal(&said.ok()?))
}

/// `direct://`, or a proxy's address.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn of_the_portal(said: &[String]) -> Vec<Way> {
    let ways = said.iter().filter_map(|one| {
        if one.starts_with("direct:") {
            Some(None)
        } else {
            Proxy::read(one).map(Some)
        }
    });
    ways.collect()
}

#[cfg(target_os = "macos")]
fn asks_the_system(host: &str, _: u16) -> Option<Vec<Way>> {
    let mut asks = std::process::Command::new("/usr/sbin/scutil");
    let asked = asks.arg("--proxy").stdin(std::process::Stdio::null());
    let said = asked.output().ok().filter(|said| said.status.success())?;
    Some(of_scutil(&String::from_utf8_lossy(&said.stdout), host))
}

#[cfg(not(unix))]
fn asks_the_system(_: &str, _: u16) -> Option<Vec<Way>> {
    None
}

/// What `scutil --proxy` prints of a Mac's settings: `Key : value` on each line, and the exceptions
/// numbered in a list of their own. What stands further in is of one network card alone.
#[cfg(any(test, target_os = "macos"))]
fn of_scutil(printed: &str, host: &str) -> Vec<Way> {
    let value = |name: &str| {
        printed.lines().find_map(|line| {
            let own = line.strip_prefix("  ")?;
            own.strip_prefix(name)?.strip_prefix(" : ")
        })
    };
    let from = { printed.lines() }.skip_while(|line| !line.starts_with("  ExceptionsList : "));
    let mut exceptions = { from.skip(1).map(str::trim) }.take_while(|line| *line != "}");
    let is_left_out = |line: &str| {
        let entry = line.split_once(" : ");
        entry.is_some_and(|(_, entry)| is_like(entry, host))
    };
    if exceptions.any(is_left_out) {
        return Vec::new();
    }
    // As a browser takes them: the one for such addresses, then the one for all.
    let of = |name: &str, kind: Kind| {
        let is_on = value(&format!("{name}Enable")) == Some("1");
        let host = value(&format!("{name}Proxy")).filter(|host| is_on && !host.is_empty())?;
        Some(Proxy {
            kind,
            host: host.trim_matches(['[', ']']).to_owned(),
            port: value(&format!("{name}Port"))?.parse().ok()?,
            // The Keychain has it, and only the system's own programs ask there.
            login: None,
        })
    };
    let one = of("HTTPS", Kind::Http).or_else(|| of("SOCKS", Kind::Socks));
    one.map(Some).into_iter().collect()
}

/// Whether the host is what the entry of a Mac's exceptions says, where `*` stands for anything.
#[cfg(any(test, target_os = "macos"))]
fn is_like(entry: &str, host: &str) -> bool {
    let (entry, host) = (entry.to_ascii_lowercase(), host.to_ascii_lowercase());
    let mut parts = entry.split('*');
    let Some(mut rest) = parts.next().and_then(|first| host.strip_prefix(first)) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else {
        return rest.is_empty();
    };
    for part in parts {
        let Some(at) = rest.find(part) else {
            return false;
        };
        rest = &rest[at + part.len()..];
    }
    rest.ends_with(last)
}

#[cfg(test)]
mod tests {
    use tokio::io::duplex;

    use super::*;

    fn read(said: &str) -> Proxy {
        Proxy::read(said).unwrap_or_else(|| panic!("{said} is one"))
    }

    fn at(proxy: &Proxy) -> (Kind, &str, u16) {
        (proxy.kind, proxy.host.as_str(), proxy.port)
    }

    #[test]
    fn a_proxy_is_read_as_it_is_written() {
        for (said, kind, host, port) in [
            (
                "proxy.example.org:3128",
                Kind::Http,
                "proxy.example.org",
                3128,
            ),
            (
                "http://proxy.example.org",
                Kind::Http,
                "proxy.example.org",
                80,
            ),
            (
                "https://proxy.example.org/",
                Kind::Https,
                "proxy.example.org",
                443,
            ),
            ("socks5://192.0.2.7", Kind::Socks, "192.0.2.7", 1080),
            (
                "socks://[2001:db8::7]:9050",
                Kind::Socks,
                "2001:db8::7",
                9050,
            ),
        ] {
            let proxy = read(said);
            assert_eq!(at(&proxy), (kind, host, port), "{said}");
            assert!(proxy.login.is_none());
        }
        let login = read("http://me:p%40ss@proxy.example.org:3128").login;
        assert_eq!(login, Some(("me".to_owned(), "p@ss".to_owned())));
        for said in [
            "socks4://192.0.2.7:1080",
            "ftp://proxy.example.org",
            "http://",
            "",
        ] {
            assert!(Proxy::read(said).is_none(), "{said}");
        }
    }

    #[tokio::test]
    async fn what_is_near_has_no_proxy() {
        for host in [
            "localhost",
            "app.localhost",
            "studio",
            "studio.local",
            "127.0.0.1",
            "::1",
            "192.168.1.20",
            "10.0.0.4",
            "100.101.1.2",
            "fd7a:115c:a1e0::7",
        ] {
            assert!(is_near(host), "{host}");
            assert!(ways_to(host, 443).await.is_empty(), "{host}");
        }
        for host in [
            "example.org",
            "192.0.2.7",
            "2001:db8::7",
            "box.example.ts.net",
        ] {
            assert!(!is_near(host), "{host}");
        }
    }

    #[test]
    fn the_variables_of_a_shell_count_with_what_they_leave_out() {
        let of = |all: &[(&str, &str)], host: &str| {
            let variable = |name: &str| {
                let found = all.iter().find(|(own, _)| *own == name);
                found.map(|(_, said)| (*said).to_owned())
            };
            let ways = of_variables(variable, host, 443);
            ways.first().cloned().flatten().map(|proxy| proxy.host)
        };
        let host = "relay.example.org";
        assert_eq!(of(&[], host), None);
        assert_eq!(of(&[("http_proxy", "http://a:1")], host), None);
        assert_eq!(
            of(&[("HTTPS_PROXY", "http://a:1")], host).as_deref(),
            Some("a")
        );
        let both = [
            ("https_proxy", "b:1"),
            ("HTTPS_PROXY", "a:1"),
            ("all_proxy", "c:1"),
        ];
        assert_eq!(of(&both, host).as_deref(), Some("b"));
        assert_eq!(
            of(&[("ALL_PROXY", "socks5://c:1")], host).as_deref(),
            Some("c")
        );
        for (but, is_out) in [
            ("*", true),
            ("example.org", true),
            ("other.org, .example.org", true),
            ("*.example.org", true),
            ("relay.example.org:443", true),
            ("relay.example.org:8443", false),
            ("ample.org", false),
            ("192.168.0.0/16", false),
        ] {
            let all = [("https_proxy", "a:1"), ("no_proxy", but)];
            assert_eq!(of(&all, host).is_none(), is_out, "{but}");
        }
    }

    #[test]
    fn the_desktop_names_them_in_their_order() {
        let said = ["http://a.example.org:3128", "socks4://b:1", "direct://"].map(str::to_owned);
        let ways = of_the_portal(&said);
        assert_eq!(ways.len(), 2);
        assert_eq!(ways[0].as_ref().map(|one| one.port), Some(3128));
        assert!(ways[1].is_none());
    }

    #[test]
    fn a_macs_settings_are_read() {
        const PRINTED: &str = "<dictionary> {
  ExceptionsList : <array> {
    0 : *.corp.example
    1 : 169.254/16
  }
  ExcludeSimpleHostnames : 0
  FTPPassive : 1
  HTTPEnable : 0
  HTTPSEnable : 1
  HTTPSPort : 3128
  HTTPSProxy : proxy.example.org
  SOCKSEnable : 1
  SOCKSPort : 1080
  SOCKSProxy : 192.0.2.7
}
";
        let of = |printed: &str, host: &str| of_scutil(printed, host).first().cloned().flatten();
        let first = of(PRINTED, "relay.example.org").expect("one");
        assert_eq!(at(&first), (Kind::Http, "proxy.example.org", 3128));
        assert!(of(PRINTED, "git.corp.example").is_none());
        let off = PRINTED.replace("HTTPSEnable : 1", "HTTPSEnable : 0");
        let second = of(&off, "relay.example.org").expect("the other");
        assert_eq!(at(&second), (Kind::Socks, "192.0.2.7", 1080));
        assert!(of("<dictionary> {\n}\n", "relay.example.org").is_none());
        let of_a_card = "<dictionary> {\n  __SCOPED__ : <dictionary> {\n    en0 : <dictionary> {\n      \
            HTTPSEnable : 1\n      HTTPSPort : 1\n      HTTPSProxy : a\n    }\n  }\n}\n";
        assert!(of(of_a_card, "relay.example.org").is_none());
        assert!(is_like("*", "a.b") && is_like("a.*.c", "a.b.c") && is_like("a.b", "A.b"));
        assert!(!is_like("a.*.c", "a.b.d") && !is_like("b", "a.b"));
    }

    /// What is asked of a proxy that answers so, and what comes of it.
    async fn asked(proxy: &Proxy, host: &str, says: &[&[u8]]) -> (Vec<u8>, io::Result<Vec<u8>>) {
        let (mut line, mut there) = duplex(4096);
        for one in says {
            there.write_all(one).await.expect("said");
        }
        there.write_all(b"after").await.expect("said");
        let led = proxy.leads_to(&mut line, host, 443).await;
        let mut asked = vec![0; 4096];
        let read = there.read(&mut asked).await.expect("asked");
        asked.truncate(read);
        let led = match led {
            Ok(()) => {
                let mut after = vec![0; 5];
                line.read_exact(&mut after).await.expect("the rest");
                Ok(after)
            }
            Err(why) => Err(why),
        };
        (asked, led)
    }

    #[tokio::test]
    async fn an_http_proxy_is_asked_for_a_tunnel() {
        let proxy = read("http://me:secret@proxy.example.org:3128");
        let (asks, led) = asked(
            &proxy,
            "relay.example.org",
            &[b"HTTP/1.1 200 Fine\r\nA: b\r\n\r\n"],
        )
        .await;
        assert_eq!(
            led.expect("open"),
            b"after",
            "what comes after the head is kept"
        );
        assert_eq!(
            String::from_utf8_lossy(&asks),
            "CONNECT relay.example.org:443 HTTP/1.1\r\nHost: relay.example.org:443\r\n\
             Proxy-Authorization: Basic bWU6c2VjcmV0\r\n\r\n"
        );
        for (says, why) in [
            (&b"HTTP/1.1 407 No\r\n\r\n"[..], "wants a name"),
            (b"HTTP/1.0 403 No\r\n\r\n", "(403)"),
            (b"<html>\r\n\r\n", "something else"),
        ] {
            let (_, led) = asked(&proxy, "2001:db8::7", &[says]).await;
            let words = led.expect_err("refused").to_string();
            assert!(words.contains(why) && !words.contains("secret"), "{words}");
        }
    }

    #[tokio::test]
    async fn a_socks_proxy_is_told_the_name() {
        let open = [5, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        let proxy = read("socks5://192.0.2.7:1080");
        let (asks, led) = asked(&proxy, "a.org", &[&[5, 0], &open]).await;
        assert_eq!(led.expect("open"), b"after");
        assert_eq!(asks, b"\x05\x01\x00\x05\x01\x00\x03\x05a.org\x01\xbb");
        let proxy = read("socks5://me:pw@192.0.2.7:1080");
        let (asks, led) = asked(&proxy, "192.0.2.9", &[&[5, 2], &[1, 0], &open]).await;
        assert!(led.is_ok());
        assert_eq!(
            asks,
            b"\x05\x02\x00\x02\x01\x02me\x02pw\x05\x01\x00\x01\xc0\x00\x02\x09\x01\xbb"
        );
        let (_, led) = asked(&proxy, "a.org", &[&[5, 2], &[1, 1]]).await;
        assert!(led.is_err(), "not that password");
        let (_, led) = asked(&proxy, "a.org", &[&[5, 0], &[5, 5, 0, 1]]).await;
        assert!(led.is_err(), "nobody there");
    }
}
