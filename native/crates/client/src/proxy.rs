//! The proxy of this computer: which one leads to an address outside, and the way through it. The web
//! app has this from its browser, which follows the system's settings.
//!
//! On Linux the desktop is asked for the address (the portal `ProxyResolver`, which also runs the
//! scripts of GNOME's settings), and the variables count that a shell has where the desktop has no
//! proxy set. A Mac is asked for its settings; the script of one that has only that (PAC) is not run,
//! and such a computer goes direct as before.
//!
//! Only what is encrypted goes through a proxy ([`crate::transport`]): it is told a name and a port and
//! sees nothing of what is said. This computer, those of its networks and Tailscale's are never
//! behind one ([`is_near`]).
//!
//! Nothing goes around a proxy that is set: one that cannot be used, that is away or says no is a
//! failure with a [`Fault`]. Only what the settings themselves name after it is tried. A computer that
//! does not say whether it has one is no computer without one.

use std::collections::HashMap;
use std::io;
use std::net::IpAddr;
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::sync::watch;
use tokio::time::Instant;
use url::Url;

use crate::outside::percent_decoded;
use crate::transport::{is_at_home, is_tailscales};

/// How long the system may take to say it. Usually some milliseconds, but a script (PAC) may have to
/// be loaded first.
#[cfg(all(not(test), unix, not(target_os = "macos")))]
const SYSTEM: Duration = Duration::from_secs(8);
/// After this it is looked whether a proxy is set at all. If not, nothing waits for the answer.
const QUICK: Duration = Duration::from_millis(100);
/// How long a program of the system's may take to print a setting. Some milliseconds are usual; what a
/// busy computer needs longer for is waited for, as without it nobody can say that there is no proxy.
#[cfg(unix)]
const PRINTS: Duration = Duration::from_secs(5);
/// What was said of an address counts this long, in the same network.
const HOLDS: Duration = Duration::from_secs(10);
/// A system that has no proxy set and does not answer is not asked again sooner.
const HANGS: Duration = Duration::from_mins(5);
/// A desktop that named a proxy counts this long as one that has one, whatever its settings say: it may
/// have it from elsewhere.
const NAMED: Duration = Duration::from_mins(5);
/// Who gives up sooner was not kept waiting by a proxy.
const SLOW: Duration = Duration::from_secs(1);
/// Who gave up looks for the reason at once.
const JUST_NOW: Duration = Duration::from_secs(1);
/// A name that did not lead to a machine at home is not looked up again sooner.
const OUTSIDE: Duration = Duration::from_mins(1);
/// A proxy that was not reached is tried after the others for this long, as Chromium does
/// (`kDefaultRetryDelay` in `net/proxy_resolution/proxy_list.cc`).
const BAD: Duration = Duration::from_mins(5);
/// The head of a proxy's answer is not longer.
const LONGEST_HEAD: usize = 16 * 1024;

const UNUSABLE: &str = "The proxy that is set on this computer cannot be used: talia knows HTTP, \
    HTTPS and SOCKS 5 proxies. In a password the signs #, / and ? have to be written as %23, %2F and \
    %3F.";
const UNSAID: &str = "This computer did not say which proxy it uses, so nothing was sent. The next try asks \
    it again.";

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

/// One after the other is tried.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Way {
    /// The settings name this themselves.
    Direct,
    Through(Proxy),
    /// There is a proxy and it cannot be used, which these words say. Nothing goes around it.
    Barred(&'static str),
}

impl Way {
    pub(crate) fn read(said: &str) -> Self {
        Proxy::read(said).map_or(Self::Barred(UNUSABLE), Self::Through)
    }
}

/// What went wrong at the proxy, or on the way to it: whoever was meant has no part in it. It is what
/// an [`io::Error`] holds.
#[derive(Debug, thiserror::Error)]
#[error("{words}")]
pub(crate) struct Fault {
    words: String,
    says_no: bool,
}

impl Fault {
    pub(crate) fn of(error: &io::Error) -> Option<&Self> {
        error.get_ref()?.downcast_ref()
    }

    /// It was reached and does not lead there. That is its owner's word: no other way is tried, as in
    /// browsers.
    pub(crate) fn says_no(&self) -> bool {
        self.says_no
    }

    fn error(kind: io::ErrorKind, words: String, says_no: bool) -> io::Error {
        io::Error::new(kind, Self { words, says_no })
    }
}

fn refused(why: &str) -> io::Error {
    let words = format!("The proxy that is set on this computer {why}.");
    Fault::error(io::ErrorKind::ConnectionRefused, words, true)
}

pub(crate) fn barred(words: &str) -> io::Error {
    Fault::error(io::ErrorKind::Unsupported, words.to_owned(), false)
}

/// There is no connection to it, for this reason.
pub(crate) fn away(error: &io::Error) -> io::Error {
    let why = error.to_string();
    let why = why.trim_end_matches('.');
    let words = format!("The proxy that is set on this computer is not reached: {why}.");
    Fault::error(error.kind(), words, false)
}

pub(crate) fn silent() -> io::Error {
    let words = "The proxy that is set on this computer did not answer in time.";
    Fault::error(io::ErrorKind::TimedOut, words.to_owned(), false)
}

impl Proxy {
    /// As it stands in a variable, or as the system says it. None for one of a kind that is not spoken
    /// here, and for one with more in it than belongs there: a `#` or `/` that a password has as it is
    /// makes the name before it the host.
    pub(crate) fn read(said: &str) -> Option<Self> {
        let said = said.trim();
        let url = if said.contains("://") {
            Url::parse(said)
        } else {
            Url::parse(&format!("http://{said}"))
        };
        let url = url.ok()?;
        let is_bare = matches!(url.path(), "" | "/");
        if !is_bare || url.query().is_some() || url.fragment().is_some() {
            return None;
        }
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
        let led = match self.kind {
            Kind::Http | Kind::Https => self.connects(line, host, port).await,
            Kind::Socks => self.relays(line, host, port).await,
        };
        led.map_err(|error| match error.kind() {
            _ if Fault::of(&error).is_some() => error,
            io::ErrorKind::UnexpectedEof => {
                let words = "The proxy that is set on this computer hung up.";
                Fault::error(error.kind(), words.to_owned(), false)
            }
            _ => away(&error),
        })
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
                return Err(refused("answers something else"));
            }
            head.push(line.read_u8().await?);
        }
        let head = String::from_utf8_lossy(&head);
        let status = head.strip_prefix("HTTP/1.");
        let status = status.and_then(|rest| rest.split_whitespace().nth(1)?.parse::<u16>().ok());
        match status {
            Some(200..=299) => Ok(()),
            Some(407) => Err(refused("wants a name and a password")),
            Some(status) => Err(refused(&format!("does not lead there ({status})"))),
            None => Err(refused("answers something else")),
        }
    }

    /// RFC 1928, and 1929 for the login.
    async fn relays<L>(&self, line: &mut L, host: &str, port: u16) -> io::Result<()>
    where
        L: AsyncRead + AsyncWrite + Unpin,
    {
        let too_long = |_| refused("cannot be told a name of this length");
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
                    return Err(refused("does not take the name and the password"));
                }
            }
            ([5, _], _) => return Err(refused("wants a name and a password")),
            _ => return Err(refused("answers something else")),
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
            return Err(refused(&format!("does not lead there ({})", answer[1])));
        }
        // The address that it has for this, which is of no use.
        let rest = match answer[3] {
            1 => 4,
            4 => 16,
            3 => usize::from(line.read_u8().await?),
            _ => return Err(refused("answers something else")),
        };
        let mut rest = vec![0; rest + 2];
        line.read_exact(&mut rest).await?;
        Ok(())
    }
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

/// What the settings of the system say of an address.
enum Said {
    /// One after the other; empty and [`Way::Direct`] alone are the same.
    Ways(Vec<Way>),
    /// They were read, and there is none.
    #[cfg_attr(
        all(unix, not(target_os = "macos"), not(test)),
        expect(dead_code, reason = "the portal says `direct://`")
    )]
    Nobody,
    /// Whoever could tell did not: it is late or broken, or there is no such service.
    Unclear,
}

/// How a computer says which proxies it has. May take a while: not for a thread that others need.
trait Asks: Send + Sync {
    fn system(&self, host: &str, port: u16) -> Said;
    /// Whether the system's settings name a proxy at all, for whichever addresses. None: they do not say.
    fn is_set(&self) -> Option<bool>;
    fn variable(&self, name: &str) -> Option<String>;
}

/// One address, and what was said of it. None until then.
struct Question {
    at: Instant,
    answer: watch::Receiver<Option<Vec<Way>>>,
}

impl Question {
    /// Whoever asked is gone with the answer, as where a runtime was made for one request.
    fn is_left(&self) -> bool {
        self.answer.has_changed().is_err() && self.answer.borrow().is_none()
    }

    /// The computer did not say it. The next one asks again.
    fn is_unsaid(&self) -> bool {
        let answer = self.answer.borrow();
        matches!(answer.as_deref(), Some([Way::Barred(UNSAID)]))
    }
}

/// On a thread of its own: a runtime that ends does not wait for it.
#[cfg(not(test))]
async fn aside<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tells, told) = tokio::sync::oneshot::channel();
    let thread = std::thread::Builder::new().name("proxies".to_owned());
    let begun = thread.spawn(move || {
        let _ = tells.send(work());
    });
    begun.ok()?;
    told.await.ok()
}

/// A clock that a test has stopped does not run on while this is worked at.
#[cfg(test)]
async fn aside<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(work).await.ok()
}

#[derive(Default)]
struct Known {
    /// Counts the networks, as [`crate::internet::Internet::network`]: the next one has its own proxy.
    network: u64,
    asked: HashMap<(String, u16), Question>,
    outside: HashMap<String, Instant>,
    bad: HashMap<(String, u16), Instant>,
    hangs: Option<Instant>,
    /// When the desktop last named a proxy.
    named: Option<Instant>,
    /// Who gave up while a proxy, or the word which one it is, was waited for; by where it was to lead.
    left: HashMap<(String, u16), (Instant, On)>,
}

/// What a connection waits for before it is there.
#[derive(Clone, Copy)]
enum On {
    TheComputer,
    AProxy,
}

/// A connection that is made over a proxy, or that may have to be. Whoever waits for it may give up
/// sooner than it does: then the reason is kept for them ([`Proxies::gave_up`]).
pub(crate) struct Waits {
    proxies: Proxies,
    at: (String, u16),
    began: Instant,
    /// The one that is asked, since then, where the settings have another one after it.
    asks: Option<(Proxy, Instant)>,
    on: On,
    is_over: bool,
}

impl Waits {
    pub(crate) fn on(&mut self, proxy: &Proxy, is_alone: bool) {
        self.on = On::AProxy;
        self.asks = (!is_alone).then(|| (proxy.clone(), Instant::now()));
    }

    /// There is something else to say of it now.
    pub(crate) fn ends(mut self) {
        self.is_over = true;
    }
}

impl Drop for Waits {
    fn drop(&mut self) {
        if self.is_over || self.began.elapsed() < SLOW {
            return;
        }
        if let Some((proxy, since)) = &self.asks
            && since.elapsed() >= crate::transport::REACHES
        {
            self.proxies.is_bad(proxy);
        }
        let left = (Instant::now(), self.on);
        self.proxies.known().left.insert(self.at.clone(), left);
    }
}

/// The proxies of this computer, with what is remembered of them. A clone is the same one.
#[derive(Clone)]
pub(crate) struct Proxies {
    asks: Arc<dyn Asks>,
    known: Arc<Mutex<Known>>,
}

impl Default for Proxies {
    /// Those of this computer; in a test there are none.
    #[cfg(not(test))]
    fn default() -> Self {
        static SHARED: std::sync::OnceLock<Proxies> = std::sync::OnceLock::new();
        let shared = SHARED.get_or_init(|| Self::of(Arc::new(Computer)));
        shared.clone()
    }

    #[cfg(test)]
    fn default() -> Self {
        Self::of(Arc::new(tests::Made::default()))
    }
}

impl Proxies {
    fn of(asks: Arc<dyn Asks>) -> Self {
        Self {
            asks,
            known: Arc::default(),
        }
    }

    /// A computer on which a shell has this `https_proxy`, or none.
    #[cfg(test)]
    pub(crate) fn of_a_shell(https_proxy: &str) -> Self {
        Self::of(Arc::new(tests::Made::with(&[("https_proxy", https_proxy)])))
    }

    /// One whose desktop names these for each address, as the portal does.
    #[cfg(test)]
    pub(crate) fn of_a_desktop(said: &[String]) -> Self {
        Self::of(Arc::new(tests::Made::says(of_the_portal(said))))
    }

    /// One whose desktop names so many proxies, and where these are nobody says.
    #[cfg(test)]
    pub(crate) fn of_silent_ones(count: usize) -> crate::transport::Trust {
        let names: Vec<String> = { 0..count }
            .map(|n| format!("silent{n}.example.org"))
            .collect();
        let said: Vec<String> = names
            .iter()
            .map(|name| format!("http://{name}:3128"))
            .collect();
        let trust = crate::transport::Trust::with(Self::of_a_desktop(&said));
        for name in &names {
            trust.lead(name, &[]);
        }
        trust
    }

    /// One with a proxy, whose desktop does not say which as long as the second is there.
    #[cfg(test)]
    pub(crate) fn of_a_silent_desktop() -> (Self, impl Sized) {
        let (tells, waits) = std::sync::mpsc::channel();
        (Self::of(Arc::new(tests::Made::waits(waits))), tells)
    }

    fn known(&self) -> MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn known_in(&self, network: u64) -> MutexGuard<'_, Known> {
        let mut known = self.known();
        if known.network != network {
            *known = Known {
                network,
                ..Known::default()
            };
        }
        known
    }

    /// The ways to this `https` or `wss` address that are set on this computer. None when nothing is.
    /// It is asked once for all who want to know at the same time, and goes on when they give up.
    pub(crate) async fn ways_to(&self, host: &str, port: u16, network: u64) -> Vec<Way> {
        if is_near(host) {
            return Vec::new();
        }
        loop {
            let mut answer = self.asked(host, port, network);
            if let Ok(said) = answer.wait_for(Option::is_some).await {
                return said.clone().unwrap_or_default();
            }
        }
    }

    /// The question that there is, or a new one.
    fn asked(&self, host: &str, port: u16, network: u64) -> watch::Receiver<Option<Vec<Way>>> {
        let mut known = self.known_in(network);
        let counts =
            |one: &Question| one.at.elapsed() < HOLDS && !one.is_left() && !one.is_unsaid();
        known.asked.retain(|_, one| counts(one));
        let asked = known.asked.entry((host.to_owned(), port));
        let asked = asked.or_insert_with(|| {
            let (tells, answer) = watch::channel(None);
            let (this, host) = (self.clone(), host.to_owned());
            tokio::spawn(async move { this.finds_out(&host, port, &tells).await });
            Question {
                at: Instant::now(),
                answer,
            }
        });
        asked.answer.clone()
    }

    async fn finds_out(&self, host: &str, port: u16, tells: &watch::Sender<Option<Vec<Way>>>) {
        let own = self.of_the_variables(host, port);
        let hung = { self.known().hangs }.is_some_and(|at| at.elapsed() < HANGS);
        if hung && self.is_set().await == Some(false) {
            tells.send_replace(Some(own));
            return;
        }
        let (asks, name) = (Arc::clone(&self.asks), host.to_owned());
        let mut system = pin!(aside(move || asks.system(&name, port)));
        let said = if let Ok(said) = tokio::time::timeout(QUICK, &mut system).await {
            said
        } else {
            if self.is_set().await == Some(false) {
                self.known().hangs = Some(Instant::now());
                tells.send_replace(Some(own.clone()));
            }
            system.await
        };
        let said = said.unwrap_or(Said::Unclear);
        if !matches!(said, Said::Unclear) {
            self.known().hangs = None;
        }
        let ways = match said {
            Said::Ways(ways) if ways.iter().any(|way| *way != Way::Direct) => {
                self.known().named = Some(Instant::now());
                ways
            }
            // The desktop says the same for an address that is left out and where nothing is set.
            Said::Ways(_) if own.is_empty() || self.is_set_there().await == Some(true) => {
                Vec::new()
            }
            Said::Ways(_) | Said::Nobody => own,
            // One that a shell has is one of this computer's too: nothing goes around it.
            Said::Unclear if !own.is_empty() || self.is_set().await == Some(false) => own,
            Said::Unclear => vec![Way::Barred(UNSAID)],
        };
        tells.send_replace(Some(ways));
    }

    fn of_the_variables(&self, host: &str, port: u16) -> Vec<Way> {
        of_variables(|name| self.asks.variable(name), host, port)
    }

    /// Whether a proxy is set. None: nobody can tell.
    async fn is_set(&self) -> Option<bool> {
        let named = { self.known().named }.is_some_and(|at| at.elapsed() < NAMED);
        if named {
            return Some(true);
        }
        self.is_set_there().await
    }

    /// The same, as the system's settings have it now.
    async fn is_set_there(&self) -> Option<bool> {
        let asks = Arc::clone(&self.asks);
        aside(move || asks.is_set()).await.flatten()
    }

    /// A connection to there begins, over a proxy or not: that is not known yet.
    pub(crate) fn waits(&self, host: &str, port: u16) -> Waits {
        Waits {
            proxies: self.clone(),
            at: (host.to_owned(), port),
            began: Instant::now(),
            asks: None,
            on: On::TheComputer,
            is_over: false,
        }
    }

    /// Why a connection to there was not made in the time that its caller had, where the proxy is the
    /// reason. Who gives up asks this at once.
    pub(crate) fn gave_up(&self, host: &str, port: u16) -> Option<io::Error> {
        let mut known = self.known();
        known.left.retain(|_, (at, _)| at.elapsed() < JUST_NOW);
        let (_, on) = known.left.get(&(host.to_owned(), port))?;
        Some(match on {
            On::TheComputer => barred(UNSAID),
            On::AProxy => silent(),
        })
    }

    /// Whether it was looked up lately that this name does not lead to a machine at home.
    pub(crate) fn is_outside(&self, host: &str, network: u64) -> bool {
        let known = self.known_in(network);
        { known.outside.get(host) }.is_some_and(|at| at.elapsed() < OUTSIDE)
    }

    pub(crate) fn leads_outside(&self, host: &str, network: u64) {
        let mut known = self.known_in(network);
        known.outside.retain(|_, at| at.elapsed() < OUTSIDE);
        known.outside.insert(host.to_owned(), Instant::now());
    }

    /// Those that were not reached lately come last.
    pub(crate) fn in_turn(&self, mut ways: Vec<Way>) -> Vec<Way> {
        let mut known = self.known();
        known.bad.retain(|_, at| at.elapsed() < BAD);
        ways.sort_by_key(|way| match way {
            Way::Through(proxy) => known.bad.contains_key(&(proxy.host.clone(), proxy.port)),
            Way::Direct | Way::Barred(_) => false,
        });
        ways
    }

    /// This one was not reached.
    pub(crate) fn is_bad(&self, proxy: &Proxy) {
        let at = (proxy.host.clone(), proxy.port);
        self.known().bad.insert(at, Instant::now());
    }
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
    vec![Way::read(&said)]
}

/// Whether an entry of `NO_PROXY` means this host: `example.org` and `.example.org` all under it too,
/// `203.0.113.0/24` all numbers of a network, `[2001:db8::7]` one with or without a port behind it.
fn is_left_out(entry: &str, host: &str, port: u16) -> bool {
    if entry == "*" {
        return true;
    }
    if let Some((network, bits)) = entry.split_once('/') {
        let network = network.trim_matches(['[', ']']).parse::<IpAddr>();
        return match (network, bits.parse::<u32>(), host.parse::<IpAddr>()) {
            (Ok(network), Ok(bits), Ok(ip)) => is_within(ip, network, bits),
            _ => false,
        };
    }
    let (entry, of) = match entry.rsplit_once(':') {
        // The last part of a number without brackets is no port.
        Some((name, of)) if !name.contains(':') || name.ends_with(']') => (name, Some(of)),
        _ => (entry, None),
    };
    if of.is_some_and(|of| of.parse::<u16>() != Ok(port)) {
        return false;
    }
    let entry = entry.trim_matches(['[', ']']);
    if let (Ok(entry), Ok(ip)) = (entry.parse::<IpAddr>(), host.parse::<IpAddr>()) {
        return entry == ip;
    }
    let name = entry.trim_start_matches('*').trim_start_matches('.');
    let (name, host) = (name.to_ascii_lowercase(), host.to_ascii_lowercase());
    let above = host.strip_suffix(name.as_str());
    !name.is_empty() && above.is_some_and(|above| above.is_empty() || above.ends_with('.'))
}

/// Whether the first `bits` of both are the same.
fn is_within(ip: IpAddr, network: IpAddr, bits: u32) -> bool {
    match (ip, network) {
        (IpAddr::V4(ip), IpAddr::V4(network)) if bits <= 32 => {
            (ip.to_bits() ^ network.to_bits()).leading_zeros() >= bits
        }
        (IpAddr::V6(ip), IpAddr::V6(network)) if bits <= 128 => {
            (ip.to_bits() ^ network.to_bits()).leading_zeros() >= bits
        }
        _ => false,
    }
}

/// This one.
#[cfg(not(test))]
struct Computer;

#[cfg(all(not(test), unix, not(target_os = "macos")))]
impl Asks for Computer {
    fn system(&self, host: &str, port: u16) -> Said {
        let at = if host.contains(':') {
            format!("https://[{host}]:{port}/")
        } else {
            format!("https://{host}:{port}/")
        };
        let asked = rune_dbus::Connection::session_timeout(SYSTEM).and_then(|bus| {
            bus.call::<_, Vec<String>>(
                Some("org.freedesktop.portal.Desktop"),
                "/org/freedesktop/portal/desktop",
                Some("org.freedesktop.portal.ProxyResolver"),
                "Lookup",
                &(at.as_str(),),
                SYSTEM,
            )
        });
        // Without a portal the settings may name one all the same, as they may when it breaks off or a
        // script is not loaded: `is_set` tells.
        asked.map_or(Said::Unclear, |said| Said::Ways(of_the_portal(&said)))
    }

    fn is_set(&self) -> Option<bool> {
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        if desktop
            .split(':')
            .any(|one| one.eq_ignore_ascii_case("KDE"))
        {
            let home = || Some(std::path::PathBuf::from(std::env::var_os("HOME")?).join(".config"));
            let folder = std::env::var_os("XDG_CONFIG_HOME")
                .map(Into::into)
                .or_else(home);
            let Some(folder) = folder else {
                return Some(false);
            };
            return match std::fs::read_to_string(folder.join("kioslaverc")) {
                Ok(said) => Some(is_set_in_kde(&said)),
                Err(error) => (error.kind() == io::ErrorKind::NotFound).then_some(false),
            };
        }
        // GNOME, and all that go by its settings.
        is_set_in_gnome(printed(
            "gsettings",
            &["get", "org.gnome.system.proxy", "mode"],
        ))
    }

    fn variable(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }
}

#[cfg(all(not(test), target_os = "macos"))]
impl Asks for Computer {
    fn system(&self, host: &str, _: u16) -> Said {
        match printed("/usr/sbin/scutil", &["--proxy"]) {
            Ok(said) => of_scutil(&said, host),
            Err(Unprinted::Missing) => Said::Nobody,
            Err(Unprinted::Failed | Unprinted::Unclear) => Said::Unclear,
        }
    }

    fn is_set(&self) -> Option<bool> {
        // An address that nobody leaves out.
        match self.system("", 443) {
            Said::Ways(_) => Some(true),
            Said::Nobody => Some(false),
            Said::Unclear => None,
        }
    }

    fn variable(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }
}

#[cfg(all(not(test), not(unix)))]
impl Asks for Computer {
    fn system(&self, _: &str, _: u16) -> Said {
        Said::Nobody
    }

    fn is_set(&self) -> Option<bool> {
        Some(false)
    }

    fn variable(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }
}

/// Why a program of the system's printed nothing.
#[cfg(unix)]
#[derive(Debug, PartialEq, Eq)]
enum Unprinted {
    /// It is not on this computer.
    Missing,
    /// It ended with a no: it does not know what it was asked.
    Failed,
    /// It was late, or something else went wrong.
    Unclear,
}

/// What a small program of the system's prints.
#[cfg(unix)]
fn printed(program: &str, arguments: &[&str]) -> Result<String, Unprinted> {
    use std::io::Read as _;
    use std::process::Stdio;

    let mut asks = std::process::Command::new(program);
    asks.args(arguments).stdin(Stdio::null());
    asks.stdout(Stdio::piped()).stderr(Stdio::null());
    let mut asked = asks.spawn().map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => Unprinted::Missing,
        _ => Unprinted::Unclear,
    })?;
    let began = std::time::Instant::now();
    let status = loop {
        if let Some(status) = asked.try_wait().map_err(|_| Unprinted::Unclear)? {
            break status;
        }
        if began.elapsed() >= PRINTS {
            let _ = asked.kill();
            let _ = asked.wait();
            return Err(Unprinted::Unclear);
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    let mut said = String::new();
    let read = { asked.stdout.take() }.map(|mut out| out.read_to_string(&mut said));
    match (status.code(), read) {
        (Some(0), Some(Ok(_))) => Ok(said),
        (Some(1..), _) => Err(Unprinted::Failed),
        _ => Err(Unprinted::Unclear),
    }
}

/// What `gsettings` printed of GNOME's setting. Where the program or the setting is missing no desktop
/// goes by it, and none is set: it comes with GLib's own tools. Took that for "nobody can tell", every
/// computer without them would be cut off whenever its portal is slow or away.
#[cfg(all(unix, any(test, not(target_os = "macos"))))]
fn is_set_in_gnome(printed: Result<String, Unprinted>) -> Option<bool> {
    match printed {
        Ok(mode) => Some(!matches!(mode.trim(), "" | "'none'")),
        Err(Unprinted::Missing | Unprinted::Failed) => Some(false),
        Err(Unprinted::Unclear) => None,
    }
}

/// Whether KDE's `kioslaverc` names a proxy: by hand (1), by a script (2) or one that it finds itself
/// (3). 4 stands for the variables.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn is_set_in_kde(said: &str) -> bool {
    let kind = { said.lines() }.find_map(|line| line.trim().strip_prefix("ProxyType="));
    kind.is_some_and(|kind| matches!(kind.trim(), "1" | "2" | "3"))
}

/// `direct://`, or a proxy's address.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn of_the_portal(said: &[String]) -> Vec<Way> {
    let ways = said.iter().map(|one| match one.starts_with("direct:") {
        true => Way::Direct,
        false => Way::read(one),
    });
    ways.collect()
}

/// What `scutil --proxy` prints of a Mac's settings: `Key : value` on each line, and the exceptions
/// numbered in a list of their own. What stands further in is of one network card alone. Nobody: no proxy
/// is on that is used here.
#[cfg(any(test, target_os = "macos"))]
fn of_scutil(printed: &str, host: &str) -> Said {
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
    match one {
        None => Said::Nobody,
        Some(_) if exceptions.any(is_left_out) => Said::Ways(Vec::new()),
        Some(one) => Said::Ways(vec![Way::Through(one)]),
    }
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
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::io::duplex;

    use super::*;

    /// A computer that was made up. The default has no proxy, and nobody who could tell of one.
    pub(super) struct Made {
        desktop: Mutex<Option<Vec<Way>>>,
        is_set: Mutex<Option<bool>>,
        variables: HashMap<String, String>,
        /// The desktop answers when this is over.
        waits: Mutex<Option<std::sync::mpsc::Receiver<Said>>>,
        asked: AtomicUsize,
    }

    impl Default for Made {
        fn default() -> Self {
            Self {
                desktop: Mutex::default(),
                is_set: Mutex::new(Some(false)),
                variables: HashMap::new(),
                waits: Mutex::default(),
                asked: AtomicUsize::new(0),
            }
        }
    }

    impl Made {
        pub(super) fn with(variables: &[(&str, &str)]) -> Self {
            let variables = variables.iter();
            let variables = variables.map(|&(name, said)| (name.to_owned(), said.to_owned()));
            Self {
                variables: variables.collect(),
                ..Self::default()
            }
        }

        pub(super) fn says(ways: Vec<Way>) -> Self {
            Self {
                desktop: Mutex::new(Some(ways)),
                is_set: Mutex::new(Some(true)),
                ..Self::default()
            }
        }

        pub(super) fn waits(waits: std::sync::mpsc::Receiver<Said>) -> Self {
            Self {
                is_set: Mutex::new(Some(true)),
                waits: Mutex::new(Some(waits)),
                ..Self::default()
            }
        }

        fn is_set_now(&self, is_set: Option<bool>) {
            *self.is_set.lock().expect("the setting") = is_set;
        }
    }

    impl Asks for Made {
        fn system(&self, _: &str, _: u16) -> Said {
            self.asked.fetch_add(1, Ordering::SeqCst);
            let waits = self.waits.lock().expect("the wait").take();
            if let Some(waits) = waits {
                return waits.recv().unwrap_or(Said::Unclear);
            }
            let desktop = self.desktop.lock().expect("the desktop").clone();
            desktop.map_or(Said::Unclear, Said::Ways)
        }

        fn is_set(&self) -> Option<bool> {
            *self.is_set.lock().expect("the setting")
        }

        fn variable(&self, name: &str) -> Option<String> {
            self.variables.get(name).cloned()
        }
    }

    #[test]
    fn a_proxy_that_was_not_reached_comes_last_for_a_while() {
        let proxies = Proxies::default();
        let (one, two) = (read("a:1"), read("b:1"));
        let ways = || {
            vec![
                Way::Through(one.clone()),
                Way::Through(two.clone()),
                Way::Direct,
            ]
        };
        let first = || host_of(&proxies.in_turn(ways())).map(str::to_owned);
        assert_eq!(first().as_deref(), Some("a"));
        proxies.is_bad(&one);
        assert_eq!(first().as_deref(), Some("b"));
        proxies.is_bad(&two);
        assert_eq!(first().as_deref(), Some("direct"));
        // The next network is another one.
        assert!(!proxies.is_outside(HOST, 1));
        assert_eq!(first().as_deref(), Some("a"));
    }

    /// A request that has a runtime for itself gives up, and the next one asks anew.
    #[test]
    fn a_question_that_ended_with_its_runtime_is_no_answer() {
        let (_tells, waits) = std::sync::mpsc::channel();
        let made = Arc::new(Made {
            waits: Mutex::new(Some(waits)),
            ..Made::says(vec![Way::read("a:1")])
        });
        let proxies = Proxies::of(made.clone());
        let one = || {
            let runtime = tokio::runtime::Builder::new_current_thread();
            { runtime }.enable_all().build().expect("a runtime")
        };
        let first = one();
        first.block_on(async {
            let asks = proxies.ways_to(HOST, 443, 0);
            tokio::select! {
                _ = asks => panic!("nobody answers"),
                () = is_asked(&made, 1) => {}
            }
        });
        first.shutdown_background();
        let ways = one().block_on(proxies.ways_to(HOST, 443, 0));
        assert_eq!(host_of(&ways), Some("a"));
    }

    const HOST: &str = "relay.example.org";

    fn host_of(ways: &[Way]) -> Option<&str> {
        match ways {
            [] => None,
            [Way::Through(proxy), ..] => Some(&proxy.host),
            [Way::Direct, ..] => Some("direct"),
            [Way::Barred(why), ..] => Some(why),
        }
    }

    /// Goes on until the desktop was asked so often.
    async fn is_asked(made: &Made, times: usize) {
        while made.asked.load(Ordering::SeqCst) < times {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn the_desktops_word_goes_before_the_variables_where_it_has_a_proxy() {
        let direct = || Some(vec![Way::Direct]);
        for (desktop, is_set, host) in [
            (None, Some(false), Some("a")),
            (None, Some(true), Some("a")),
            (None, None, Some("a")),
            (direct(), Some(false), Some("a")),
            (direct(), None, Some("a")),
            // The address is left out there.
            (direct(), Some(true), None),
            (Some(vec![Way::read("b:1")]), Some(true), Some("b")),
            (
                Some(vec![Way::read("socks4://b:1")]),
                Some(true),
                Some(UNUSABLE),
            ),
        ] {
            let mut made = Made::with(&[("https_proxy", "a:1")]);
            (made.desktop, made.is_set) = (Mutex::new(desktop), Mutex::new(is_set));
            let ways = Proxies::of(Arc::new(made)).ways_to(HOST, 443, 0).await;
            assert_eq!(host_of(&ways), host);
        }
        let made = Proxies::of(Arc::new(Made::with(&[("https_proxy", "u:12#ss@a:1")])));
        assert_eq!(host_of(&made.ways_to(HOST, 443, 0).await), Some(UNUSABLE));
    }

    /// The portal broke off, a script was not loaded, or there is no portal; and what the settings say.
    #[tokio::test]
    async fn a_computer_that_does_not_say_it_is_not_one_without_a_proxy() {
        for (is_set, host) in [
            (Some(true), Some(UNSAID)),
            (None, Some(UNSAID)),
            (Some(false), None),
        ] {
            let made = Arc::new(Made::default());
            made.is_set_now(is_set);
            let proxies = Proxies::of(made.clone());
            assert_eq!(host_of(&proxies.ways_to(HOST, 443, 0).await), host);
            if is_set.is_some_and(|is_set| !is_set) {
                continue;
            }
            // That is not kept: the next one asks again.
            *made.desktop.lock().expect("the desktop") = Some(vec![Way::read("a:1")]);
            assert_eq!(host_of(&proxies.ways_to(HOST, 443, 0).await), Some("a"));
            // The desktop has it from elsewhere than its settings, and says nothing for another one.
            made.is_set_now(Some(false));
            *made.desktop.lock().expect("the desktop") = None;
            let ways = proxies.ways_to("another.example.org", 443, 0).await;
            assert_eq!(host_of(&ways), Some(UNSAID));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_program_that_is_not_there_is_told_from_one_that_does_not_say_it() {
        let of = |program: &str, arguments: &[&str]| printed(program, arguments);
        assert_eq!(of("echo", &["'none'"]), Ok("'none'\n".to_owned()));
        assert_eq!(of("talia-has-no-such-one", &[]), Err(Unprinted::Missing));
        assert_eq!(of("false", &[]), Err(Unprinted::Failed));
        assert_eq!(of("sh", &["-c", "kill -9 $$"]), Err(Unprinted::Unclear));
        for (printed, is_set) in [
            (Ok("'none'\n".to_owned()), Some(false)),
            (Ok("'manual'\n".to_owned()), Some(true)),
            (Ok("'auto'\n".to_owned()), Some(true)),
            (Err(Unprinted::Missing), Some(false)),
            (Err(Unprinted::Failed), Some(false)),
            (Err(Unprinted::Unclear), None),
        ] {
            assert_eq!(is_set_in_gnome(printed), is_set);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_is_kept_for_a_moment_in_the_same_network() {
        let made = Arc::new(Made::says(vec![Way::read("a:1")]));
        let proxies = Proxies::of(made.clone());
        for (network, passes, asked) in [
            (0, Duration::ZERO, 1),
            (0, Duration::ZERO, 1),
            (1, Duration::ZERO, 2),
            (1, HOLDS, 3),
        ] {
            tokio::time::advance(passes).await;
            let both = tokio::join!(
                proxies.ways_to(HOST, 443, network),
                proxies.ways_to(HOST, 443, network)
            );
            assert!(host_of(&both.0) == Some("a") && host_of(&both.1) == Some("a"));
            assert_eq!(made.asked.load(Ordering::SeqCst), asked);
        }
    }

    /// A script that has to be loaded first. Whoever has no proxy does not wait for it.
    #[tokio::test(start_paused = true)]
    async fn a_desktop_that_takes_its_time_is_waited_for_only_where_a_proxy_is_set() {
        for (is_set, says, host) in [
            (Some(true), Some("a:1"), Some("a")),
            (Some(true), None, Some(UNSAID)),
            (None, Some("a:1"), Some("a")),
            (None, None, Some(UNSAID)),
            (Some(false), Some("a:1"), None),
        ] {
            let (tells, waits) = std::sync::mpsc::channel();
            let made = Arc::new(Made {
                is_set: Mutex::new(is_set),
                waits: Mutex::new(Some(waits)),
                ..Made::default()
            });
            let proxies = Proxies::of(made.clone());
            let asks = |host: &'static str| {
                let proxies = proxies.clone();
                tokio::spawn(async move { proxies.ways_to(host, 443, 0).await })
            };
            let first = asks(HOST);
            is_asked(&made, 1).await;
            tokio::time::advance(QUICK).await;
            let answers = || {
                let said = says.map_or(Said::Unclear, |said| Said::Ways(vec![Way::read(said)]));
                tells.send(said).expect("it waits");
            };
            if is_set != Some(false) {
                assert!(!first.is_finished());
                answers();
                assert_eq!(host_of(&first.await.expect("an answer")), host);
                continue;
            }
            assert_eq!(host_of(&first.await.expect("an answer")), host);
            // Nor is it asked for another address while it hangs.
            assert!(
                asks("another.example.org")
                    .await
                    .expect("an answer")
                    .is_empty()
            );
            assert_eq!(made.asked.load(Ordering::SeqCst), 1);
            // Unless somebody sets one meanwhile.
            made.is_set_now(Some(true));
            *made.desktop.lock().expect("the desktop") = Some(vec![Way::read("b:1")]);
            let ways = asks("a-third.example.org").await.expect("an answer");
            assert_eq!(host_of(&ways), Some("b"));
            // It did have one: whoever asks now hears it.
            answers();
            while asks(HOST).await.expect("an answer").is_empty() {
                tokio::task::yield_now().await;
            }
        }
    }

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
            "http://me:12#ss@proxy.example.org:3128",
            "http://me:12/ss@proxy.example.org:3128",
            "http://me:p?ss@proxy.example.org:3128",
            "me:12#ss@proxy.example.org",
            "http://proxy.example.org/proxy.pac",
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
            let proxies = Proxies::of_a_shell("a:1");
            assert!(proxies.ways_to(host, 443, 0).await.is_empty(), "{host}");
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
            host_of(&of_variables(variable, host, 443)).map(str::to_owned)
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
        for (but, host, is_out) in [
            ("203.0.113.0/24", "203.0.113.9", true),
            ("203.0.113.0/24", "203.0.114.9", false),
            ("0.0.0.0/0", "203.0.114.9", true),
            ("203.0.113.0/33", "203.0.113.9", false),
            ("2001:db8::/32", "2001:db8::7", true),
            ("2001:db8::/32", "203.0.113.9", false),
            ("[2001:db8::7]", "2001:db8::7", true),
            ("[2001:db8:0::7]:443", "2001:db8::7", true),
            ("[2001:db8::7]:444", "2001:db8::7", false),
            ("2001:db8::7", "2001:db8::7", true),
            ("203.0.113.9:443", "203.0.113.9", true),
        ] {
            let all = [("https_proxy", "a:1"), ("no_proxy", but)];
            assert_eq!(of(&all, host).is_none(), is_out, "{but} {host}");
        }
    }

    #[test]
    fn the_desktop_names_them_in_their_order() {
        let said = ["http://a.example.org:3128", "socks4://b:1", "direct://"].map(str::to_owned);
        let ways = of_the_portal(&said);
        assert!(matches!(&ways[0], Way::Through(one) if one.port == 3128));
        assert!(ways[1] == Way::Barred(UNUSABLE) && ways[2] == Way::Direct);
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
        let of = |printed: &str, host: &str| match of_scutil(printed, host) {
            Said::Ways(ways) => match ways.as_slice() {
                [Way::Through(one)] => Some(one.clone()),
                _ => None,
            },
            _ => None,
        };
        let first = of(PRINTED, "relay.example.org").expect("one");
        assert_eq!(at(&first), (Kind::Http, "proxy.example.org", 3128));
        assert!(of(PRINTED, "git.corp.example").is_none());
        // It is left out, which a variable does not change; without a proxy that one counts.
        let left_out = of_scutil(PRINTED, "git.corp.example");
        assert!(matches!(left_out, Said::Ways(_)));
        assert!(matches!(
            of_scutil("<dictionary> {\n}\n", HOST),
            Said::Nobody
        ));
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

    #[test]
    fn kdes_settings_say_whether_there_is_one() {
        for (kind, is_set) in [
            ("0", false),
            ("1", true),
            ("2", true),
            ("3", true),
            ("4", false),
        ] {
            let said = format!("[Proxy Settings]\nNoProxyFor=\nProxyType={kind}\n");
            assert_eq!(is_set_in_kde(&said), is_set, "{kind}");
        }
        assert!(!is_set_in_kde("[Proxy Settings]\n"));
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
            let refused = led.expect_err("refused");
            assert!(Fault::of(&refused).is_some_and(Fault::says_no));
            let words = refused.to_string();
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
