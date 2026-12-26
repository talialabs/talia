//! `localhost` of the server's computer under another name, for a web engine that never asks a proxy
//! for `localhost` itself (`T3SocksListener.swift`, `T3TunnelWebView.swift`). That is `WKWebView`, which
//! does ask one for the names below `localhost` and takes such a page for a safe one, as it does
//! `localhost`.
//!
//! The page has the other name, the server hears its own: what goes through a [`Talk`] is changed
//! both ways. Only plain HTTP is. On the way to the page that is the heads, and texts that nothing has
//! packed; on the way to the server whatever is not packed, so that a page which saves what it was
//! given saves what was there. What goes over a WebSocket or with TLS stays as it is.
//!
//! The name has a part that no page of another site can guess, for whatever the rules that keep such
//! pages out ([`rules`]) should miss.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use url::{Host, Url};

use super::here::is_own;

const LOCALHOST: &[u8] = b"localhost";
/// What of the server's computer a text of its may name.
const NAMES: [&[u8]; 3] = [LOCALHOST, b"127.0.0.1", b"[::1]"];
/// Where one of them begins is looked for this far back: a name is no longer.
const LONGEST_NAME: usize = 256;
const LONGEST_REQUEST: usize = 64 * 1024;
const LONGEST_ANSWER: usize = 256 * 1024;
/// What a page sends is held until it is whole, since its length is said before it. More than this,
/// or than there is [room](sent_room) for, goes as it is: not every server takes a body whose length
/// is not said, and some take it for an empty one.
const LONGEST_SENT: u64 = 32 * 1024 * 1024;
/// So much is held without asking for room: what a page saves while something large is sent beside it.
const SMALL: u64 = 1024 * 1024;
const PERMIT: u64 = 1024;
/// As long as the other name with a number before it can be, and more.
const HELD_BACK: usize = 64;
/// Requests that wait for their answer on one connection. An engine sends one after the other.
const MOST_ASKED: usize = 64;

/// The name of one profile's `localhost`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StandIn(Arc<str>);

/// Where an address of the engine's leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lead {
    /// To a site that is no matter of this.
    Elsewhere,
    /// To the server's computer, under this other address.
    Under(String),
    /// There, and it is such another address.
    There,
    /// There, and it has no other name. Or nobody can say where.
    Nowhere,
}

/// For what all connections of a door hold together, in [`PERMIT`]s.
pub(crate) fn sent_room() -> Arc<Semaphore> {
    Arc::new(Semaphore::new(64 * 1024))
}

/// What the engine lets no page ask for: `localhost` of this computer by whatever name, and the
/// server's, except for a page that is from there.
#[must_use]
pub fn rules() -> String {
    const START: &str = "^[a-z]+://([^/@]*@)?";
    const END: &str = "(:[0-9]+)?/";
    let own = [
        r"localhost\.*",
        r"[^/:@]*\.localhost\.*",
        r"localhost\.localdomain\.*",
        r"ip6-localhost\.*",
        r"ip6-loopback\.*",
        r"127\.[0-9.]+",
        r"0\.0\.0\.0\.*",
        r"\[::1?\]",
        r"\[::ffff:7f[0-9a-f:]+\]",
        r"\[::ffff:0:0\]",
    ];
    let mut rules: Vec<_> = { own.iter() }
        .map(|host| {
            serde_json::json!({"trigger": {"url-filter": format!("{START}{host}{END}")},
                "action": {"type": "block"}})
        })
        .collect();
    let there = format!(r"{START}([^/:@]*\.)?talia-[a-z2-7]+\.localhost{END}");
    rules.push(serde_json::json!({
        "trigger": {"url-filter": there, "if-top-url": [there]},
        "action": {"type": "ignore-previous-rules"},
    }));
    serde_json::Value::from(rules).to_string()
}

impl StandIn {
    /// One that nobody has had.
    #[must_use]
    pub fn passing() -> Self {
        let word = crate::client::random_word();
        Self::new(u128::from_str_radix(&word, 16).unwrap_or_default())
    }

    /// The same number gives the same name, so that what a page keeps is there the next time.
    #[must_use]
    pub fn new(number: u128) -> Self {
        // Its upper bits, which nobody makes another's of who knows them of one.
        let sign = |at: u32| {
            char::from(b"abcdefghijklmnopqrstuvwxyz234567"[(number >> (88 + at * 5)) as usize & 31])
        };
        Self(format!("talia-{}", (0..8).map(sign).collect::<String>()).into())
    }

    /// The name that the engine asks for instead. None for what has none.
    fn of(&self, host: &Host<&str>) -> Option<String> {
        let before = match host {
            Host::Domain(name) => {
                let name = name.trim_end_matches('.');
                name.strip_suffix("localhost")?.to_owned()
            }
            Host::Ipv4(ip) => {
                let [a, b, c, d] = ip.octets();
                format!("ip-{a}-{b}-{c}-{d}.")
            }
            Host::Ipv6(ip) if ip.is_loopback() => "ip6.".to_owned(),
            Host::Ipv6(_) => return None,
        };
        (before.is_empty() || before.ends_with('.'))
            .then(|| format!("{before}{}.localhost", self.0))
    }

    /// The host of the server's computer that this name stands for.
    #[must_use]
    pub fn host(&self, name: &str) -> Option<String> {
        let before = name.strip_suffix(".localhost")?.strip_suffix(&*self.0)?;
        if !(before.is_empty() || before.ends_with('.')) {
            return None;
        }
        String::from_utf8(self.undone(name.as_bytes()).into_owned()).ok()
    }

    /// The address that the engine is sent to for one of the server's computer. None for one it can
    /// not be sent to, and for those of others. With TLS there is none: no certificate has the name.
    #[must_use]
    pub fn address(&self, url: &str) -> Option<String> {
        let mut url = Url::parse(url).ok()?;
        let host = url.host().filter(is_own)?;
        if url.scheme() != "http" || self.is_there(&url) {
            return None;
        }
        let name = self.of(&host)?;
        url.set_host(Some(&name)).ok()?;
        Some(url.into())
    }

    /// `address` is to be all of it.
    #[must_use]
    pub fn leads(&self, address: &str) -> Lead {
        if self.shown(address).is_some() {
            return Lead::There;
        }
        let Ok(url) = Url::parse(address) else {
            return Lead::Nowhere;
        };
        if !url.host().is_some_and(|host| is_own(&host)) {
            return Lead::Elsewhere;
        }
        self.address(address).map_or(Lead::Nowhere, Lead::Under)
    }

    /// Whether a download that began at `first` may go on from `from` to `to`, where an answer leads
    /// it: to the server's computer only from there.
    #[must_use]
    pub fn follows(&self, first: &str, from: &str, to: &str) -> bool {
        let is_web = Url::parse(to).is_ok_and(|to| matches!(to.scheme(), "http" | "https"));
        is_web
            && match self.leads(to) {
                Lead::Elsewhere => true,
                Lead::There => [first, from].iter().all(|at| self.leads(at) == Lead::There),
                Lead::Under(_) | Lead::Nowhere => false,
            }
    }

    fn is_there(&self, url: &Url) -> bool {
        url.host_str().is_some_and(|name| self.host(name).is_some())
    }

    /// What the address stands for. None for one that stands for itself.
    #[must_use]
    pub fn shown(&self, address: &str) -> Option<String> {
        if let Some(inner) = address.strip_prefix("blob:") {
            return Some(format!("blob:{}", self.shown(inner)?));
        }
        let mut url = Url::parse(address).ok()?;
        let host = self.host(url.host_str()?)?;
        url.set_host(Some(&host)).ok()?;
        Some(url.into())
    }

    /// `text` of a page for the server.
    fn undone<'a>(&self, text: &'a [u8]) -> Cow<'a, [u8]> {
        let name = [self.0.as_bytes(), b".", LOCALHOST].concat();
        let mut done = Vec::new();
        let mut from = 0;
        while let Some(at) = find(&text[from..], &name) {
            done.extend_from_slice(&text[from..from + at]);
            from += at + name.len();
            if let Some((length, ip)) = number_at_end(&done) {
                done.truncate(done.len() - length);
                done.extend_from_slice(ip.as_bytes());
            } else {
                done.extend_from_slice(LOCALHOST);
            }
        }
        if from == 0 {
            return text.into();
        }
        done.extend_from_slice(&text[from..]);
        done.into()
    }

    /// How much of what a page sends can go on before more of it is there: no name is cut off, nor a
    /// number that stands before one.
    fn sure(&self, text: &[u8]) -> usize {
        let to = text.len().saturating_sub(HELD_BACK);
        let near = to.saturating_sub(HELD_BACK);
        let name = [self.0.as_bytes(), b".", LOCALHOST].concat();
        let mut from = near;
        while let Some(at) = find(&text[from..], &name) {
            let (start, end) = (from + at, from + at + name.len());
            // With "ip-255-255-255-255." before it.
            if start.saturating_sub(20) >= to {
                break;
            }
            if end > to {
                return end;
            }
            from = end;
        }
        to
    }

    /// The part `from..to` of the server's `text` for the page. No name may be cut off at `to`.
    fn done(&self, text: &[u8], (from, to): (usize, usize), kind: Text) -> Vec<u8> {
        let mut done = Vec::with_capacity(to - from + 64);
        let mut at = from;
        while at < to {
            let name = NAMES.iter().find(|name| text[at..].starts_with(name));
            let Some(name) = name.filter(|name| {
                is_whole(&text[at + name.len()..]) && self.may_begin(text, at, name, kind)
            }) else {
                done.push(text[at]);
                at += 1;
                continue;
            };
            match name.first() {
                Some(b'1') => done.extend_from_slice(b"ip-127-0-0-1."),
                Some(b'[') => done.extend_from_slice(b"ip6."),
                _ => {}
            }
            done.extend_from_slice(self.0.as_bytes());
            done.push(b'.');
            done.extend_from_slice(LOCALHOST);
            at += name.len();
        }
        done
    }

    /// Whether a host's name can begin or go on here.
    fn may_begin(&self, text: &[u8], at: usize, name: &[u8], kind: Text) -> bool {
        let far = at.saturating_sub(LONGEST_NAME);
        let is_of_name =
            |sign: &u8| sign.is_ascii_alphanumeric() || matches!(sign, b'-' | b'.' | b'_');
        let mut start = at
            - text[far..at]
                .iter()
                .rev()
                .take_while(|sign| is_of_name(sign))
                .count();
        // The two signs after a % are not of the name, nor is what a script writes for "/".
        if start > 0 && text[start - 1] == b'%' {
            start = (start + 2).min(at);
        } else if start > 0 && text[start - 1] == b'\\' && text[start..at].starts_with(b"u002") {
            start = (start + 5).min(at);
        }
        if start < at {
            let before = &text[start..at];
            let is_below = name == LOCALHOST && before.ends_with(b".");
            if !is_below || before[..before.len() - 1].ends_with(self.0.as_bytes()) {
                return false;
            }
        }
        match kind {
            Text::Head => true,
            Text::Body => {
                let before = &text[..start];
                let is_escaped = || {
                    let all = [&b"%2F"[..], b"%40", b"%22", b"%27", br"\u002F"];
                    all.iter().any(|one| {
                        let from = before.len().checked_sub(one.len());
                        from.is_some_and(|from| one.eq_ignore_ascii_case(&before[from..]))
                    })
                };
                matches!(before.last(), Some(b'/' | b'"' | b'\'' | b'`' | b'@')) || is_escaped()
            }
        }
    }

    /// From where on the end of `text` may be the beginning of a name, or needs what comes after it.
    fn uncertain(&self, text: &[u8], from: usize) -> usize {
        for name in NAMES {
            for length in (1..=name.len() + 1).rev() {
                let Some(at) = text.len().checked_sub(length).filter(|at| *at >= from) else {
                    continue;
                };
                let is = text[at..]
                    .iter()
                    .zip(name.iter().chain(b"."))
                    .all(|(one, other)| one == other);
                if is && self.may_begin(text, at, name, Text::Body) {
                    return at;
                }
            }
        }
        text.len()
    }
}

/// Where in a text a name counts. In a head everywhere. In a body only where an address or a string
/// begins: a script may well have something else of that name.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Text {
    Head,
    Body,
}

fn find(text: &[u8], what: &[u8]) -> Option<usize> {
    text.windows(what.len()).position(|one| one == what)
}

/// Whether a host's name ends where this comes after it.
fn is_whole(after: &[u8]) -> bool {
    let goes_on = |sign: Option<&u8>| {
        sign.is_some_and(|sign| sign.is_ascii_alphanumeric() || matches!(sign, b'-' | b'_'))
    };
    !(goes_on(after.first()) || after.first() == Some(&b'.') && goes_on(after.get(1)))
}

/// The number that `text` ends in as [`StandIn::of`] writes it, and how long that is there.
fn number_at_end(text: &[u8]) -> Option<(usize, String)> {
    if text.ends_with(b"ip6.") {
        return Some((4, "[::1]".to_owned()));
    }
    let digits = { text.iter().rev().skip(1) }
        .take_while(|sign| sign.is_ascii_digit() || **sign == b'-')
        .count();
    let start = text.len().checked_sub(digits + 1)?;
    let (before, number) = text.split_at(start);
    let number = std::str::from_utf8(number).ok()?.strip_prefix('-')?;
    let ip: Ipv4Addr = number.strip_suffix('.')?.replace('-', ".").parse().ok()?;
    before
        .ends_with(b"ip")
        .then(|| (digits + 3, ip.to_string()))
}

/// What is said over one connection to a port of the server's computer.
#[derive(Debug)]
pub(crate) struct Talk(Mutex<Both>);

#[derive(Debug)]
struct Both {
    names: StandIn,
    room: Arc<Semaphore>,
    up: Up,
    down: Down,
    /// For what was held and is on its way now.
    leaving: Vec<OwnedSemaphorePermit>,
    /// Of those that have no answer yet, whether it has no body.
    asked: VecDeque<bool>,
    is_begun: bool,
}

#[derive(Debug)]
enum Up {
    Head(Vec<u8>),
    Body(Body),
    /// One that is not whole yet, and how much is missing.
    Held {
        head: Vec<u8>,
        text: Vec<u8>,
        left: u64,
        room: Option<OwnedSemaphorePermit>,
    },
    /// One in pieces, whose names are changed on the way. This much of it was not sent yet.
    Changed(Body, Vec<u8>),
    /// Whatever it is, it goes as it is.
    Raw,
}

#[derive(Debug)]
enum Down {
    Head(Vec<u8>),
    Body(Body),
    /// A text whose names are changed, and whether it is sent in pieces that say their length.
    Text(Body, Changed, bool),
    Raw,
}

/// How a body ends.
#[derive(Debug)]
enum Body {
    After(u64),
    InPieces(Pieces),
    WithConnection,
}

/// Of a body in pieces (`Transfer-Encoding: chunked`), where it is.
#[derive(Debug)]
enum Pieces {
    Length(Vec<u8>),
    In(u64),
    /// The end of a line, after this much of a piece.
    After,
    /// Lines after the last piece. This much of one was heard.
    Last(usize),
}

/// A text on its way to the page.
#[derive(Debug, Default)]
struct Changed {
    /// What was not sent yet from `from` on, and before it what stands before that.
    text: Vec<u8>,
    from: usize,
}

impl Changed {
    fn goes_on(&mut self, names: &StandIn, more: &[u8], is_all: bool) -> Vec<u8> {
        self.text.extend_from_slice(more);
        let to = if is_all {
            self.text.len()
        } else {
            names.uncertain(&self.text, self.from)
        };
        let done = names.done(&self.text, (self.from, to), Text::Body);
        let gone = to.saturating_sub(LONGEST_NAME + 3);
        self.text.drain(..gone);
        self.from = to - gone;
        done
    }
}

impl Body {
    /// Takes what is of it from the front of `data`, without the lengths of its pieces. True when it
    /// is over. `Err` where it is not as it must be.
    fn takes<'a>(
        &mut self,
        data: &mut &'a [u8],
        mut each: impl FnMut(&'a [u8]),
    ) -> Result<bool, ()> {
        match self {
            Self::WithConnection => {
                each(std::mem::take(data));
                Ok(false)
            }
            Self::After(left) => {
                each(cut(data, left));
                Ok(*left == 0)
            }
            Self::InPieces(pieces) => loop {
                match pieces {
                    Pieces::In(left) => {
                        each(cut(data, left));
                        if *left > 0 {
                            return Ok(false);
                        }
                        *pieces = Pieces::After;
                    }
                    Pieces::Length(line) => {
                        let Some((sign, rest)) = data.split_first() else {
                            return Ok(false);
                        };
                        *data = rest;
                        if *sign != b'\n' {
                            line.push(*sign);
                            if line.len() > 1024 {
                                return Err(());
                            }
                            continue;
                        }
                        let length = line.split(|sign| *sign == b';').next().unwrap_or_default();
                        let length = std::str::from_utf8(length).map_err(|_| ())?;
                        let length = u64::from_str_radix(length.trim(), 16).map_err(|_| ())?;
                        *pieces = if length == 0 {
                            Pieces::Last(0)
                        } else {
                            Pieces::In(length)
                        };
                    }
                    Pieces::After | Pieces::Last(_) => {
                        let Some((sign, rest)) = data.split_first() else {
                            return Ok(false);
                        };
                        *data = rest;
                        match (&mut *pieces, *sign) {
                            (_, b'\r') => {}
                            (Pieces::After, b'\n') => *pieces = Pieces::Length(Vec::new()),
                            (Pieces::Last(0), b'\n') => return Ok(true),
                            (Pieces::Last(heard), b'\n') => *heard = 0,
                            (Pieces::Last(heard), _) if *heard < 8192 => *heard += 1,
                            _ => return Err(()),
                        }
                    }
                }
            },
        }
    }
}

/// So much of `data` as is left, at most.
fn cut<'a>(data: &mut &'a [u8], left: &mut u64) -> &'a [u8] {
    let length = usize::try_from(*left).unwrap_or(usize::MAX).min(data.len());
    let (own, rest) = data.split_at(length);
    *data = rest;
    *left -= length as u64;
    own
}

/// One piece of a body in pieces.
fn piece(to: &mut Vec<u8>, data: &[u8]) {
    if !data.is_empty() {
        to.extend_from_slice(format!("{:x}\r\n", data.len()).as_bytes());
        to.extend_from_slice(data);
        to.extend_from_slice(b"\r\n");
    }
}

fn signs(head: &[u8]) -> String {
    head.iter().map(|byte| char::from(*byte)).collect()
}

fn bytes(signs: &str) -> Vec<u8> {
    { signs.chars() }
        .map(|sign| u8::try_from(sign).unwrap_or(b'?'))
        .collect()
}

/// The head of a request or an answer: its first line and the others.
///
/// Its signs are its bytes: nobody says how they are to be read, and not all are UTF-8.
struct Head<'a> {
    first: &'a str,
    fields: Vec<(&'a str, &'a str)>,
}

impl<'a> Head<'a> {
    fn read(head: &'a str) -> Option<Self> {
        let mut lines = head.lines();
        let first = lines.next()?;
        let mut fields = Vec::new();
        for line in lines.filter(|line| !line.is_empty()) {
            let (name, value) = line.split_once(':')?;
            // Also not one that goes on from the line before.
            if name.is_empty() || name.contains(|sign: char| sign.is_ascii_whitespace()) {
                return None;
            }
            fields.push((name, value.trim_matches([' ', '\t', '\r'])));
        }
        Some(Self { first, fields })
    }

    fn field(&self, name: &str) -> Option<&'a str> {
        let mut fields = self.fields.iter();
        let field = fields.find(|(of, _)| of.eq_ignore_ascii_case(name));
        field.map(|(_, value)| *value)
    }

    /// How its body ends. `Err` where two that read it could think two things.
    fn body(&self) -> Result<Option<Body>, ()> {
        let all = |name: &str| {
            let of = self
                .fields
                .iter()
                .filter(|(of, _)| of.eq_ignore_ascii_case(name));
            of.map(|(_, value)| *value).collect::<Vec<_>>()
        };
        match (&all("transfer-encoding")[..], &all("content-length")[..]) {
            ([], []) => Ok(None),
            ([how], []) if how.eq_ignore_ascii_case("chunked") => {
                Ok(Some(Body::InPieces(Pieces::Length(Vec::new()))))
            }
            ([], [length]) if length.bytes().all(|sign| sign.is_ascii_digit()) => length
                .parse()
                .map(|length| Some(Body::After(length)))
                .map_err(|_| ()),
            _ => Err(()),
        }
    }

    fn kind(&self) -> String {
        let kind = self.field("content-type").unwrap_or_default();
        let kind = kind.split(';').next().unwrap_or_default();
        kind.trim().to_ascii_lowercase()
    }

    fn is_plain(&self) -> bool {
        self.field("content-encoding")
            .is_none_or(|how| how.is_empty() || how.eq_ignore_ascii_case("identity"))
    }

    /// Whether names in the body of a request can be changed. Not in what says how long each of its
    /// strings is, nor where the head says more of it than its length: a part of a file, or a sum.
    fn may_change(&self) -> bool {
        let kind = self.kind();
        let has_lengths = ["proto", "grpc", "msgpack", "cbor", "thrift", "avro"];
        let says_more = [
            "content-range",
            "content-md5",
            "digest",
            "content-digest",
            "repr-digest",
            "x-amz-content-sha256",
            // The body comes only once the server has said that it may.
            "expect",
        ];
        let says_more = |name: &str| {
            let name = name.to_ascii_lowercase();
            says_more.contains(&&*name)
                || name.starts_with("x-amz-checksum-")
                || name.starts_with("upload-")
        };
        self.is_plain()
            && !has_lengths.iter().any(|one| kind.contains(one))
            && !self.fields.iter().any(|(name, _)| says_more(name))
    }

    /// Whether the body is a text that can be read as it is.
    fn has_text(&self) -> bool {
        let kind = self.kind();
        let is_text = kind.starts_with("text/")
            || kind.strip_prefix("application/").is_some_and(|kind| {
                [
                    "json",
                    "javascript",
                    "x-javascript",
                    "xml",
                    "x-www-form-urlencoded",
                ]
                .contains(&kind)
                    || kind.ends_with("+json")
                    || kind.ends_with("+xml")
            });
        let is_file = { self.field("content-disposition") }
            .is_some_and(|how| how.to_ascii_lowercase().starts_with("attachment"));
        is_text && self.is_plain() && !is_file
    }

    /// It again, without the fields `but`, with those of `more`.
    fn written(&self, first: &str, but: &[&str], more: &[&str]) -> Vec<u8> {
        let mut head = format!("{first}\r\n");
        for (name, value) in &self.fields {
            if !but.iter().any(|one| one.eq_ignore_ascii_case(name)) {
                head.push_str(&format!("{name}: {value}\r\n"));
            }
        }
        for one in more {
            head.push_str(one);
            head.push_str("\r\n");
        }
        head.push_str("\r\n");
        bytes(&head)
    }
}

/// Takes the rest of a head from `data`: how long it is, once it is whole.
fn takes_head(head: &mut Vec<u8>, data: &mut &[u8]) -> bool {
    while let Some((sign, rest)) = data.split_first() {
        *data = rest;
        head.push(*sign);
        if *sign == b'\n' && (head.ends_with(b"\r\n\r\n") || head.ends_with(b"\n\n")) {
            return true;
        }
    }
    false
}

impl Talk {
    pub(crate) fn new(names: StandIn, room: Arc<Semaphore>) -> Self {
        Self(Mutex::new(Both {
            names,
            room,
            leaving: Vec::new(),
            up: Up::Head(Vec::new()),
            down: Down::Head(Vec::new()),
            asked: VecDeque::new(),
            is_begun: false,
        }))
    }

    /// What the server gets of what the page sends.
    pub(crate) fn up(&self, data: &[u8]) -> Vec<u8> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .up(data)
    }

    /// What [`Self::up`] gave has been sent, and is held by nobody any more.
    pub(crate) fn sent(&self) {
        let mut both = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        both.leaving.clear();
    }

    /// What the page gets of what the server sends.
    pub(crate) fn down(&self, data: &[u8]) -> Vec<u8> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .down(data)
    }

    /// The server has said all: what was still held of it.
    pub(crate) fn ends(&self) -> Vec<u8> {
        let mut both = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let both = &mut *both;
        match &mut both.down {
            Down::Head(head) => std::mem::take(head),
            Down::Text(Body::WithConnection, text, _) => text.goes_on(&both.names, b"", true),
            // It broke off: the page sees that too.
            _ => Vec::new(),
        }
    }
}

impl Both {
    /// It is not understood, or is something else from here on.
    fn is_raw(&mut self) {
        self.up = Up::Raw;
        self.down = Down::Raw;
    }

    fn up(&mut self, mut data: &[u8]) -> Vec<u8> {
        let mut sent = Vec::new();
        if !self.is_begun && !data.is_empty() {
            self.is_begun = true;
            // Not TLS, whose first byte is 0x16, and nothing else that is no HTTP.
            if !data[0].is_ascii_uppercase() {
                self.is_raw();
            }
        }
        while !data.is_empty() {
            match &mut self.up {
                Up::Raw => {
                    sent.extend_from_slice(data);
                    break;
                }
                Up::Head(head) => {
                    if takes_head(head, &mut data) {
                        let head = std::mem::take(head);
                        self.asks(&head, &mut sent);
                    } else if head.len() > LONGEST_REQUEST {
                        sent.append(head);
                        self.is_raw();
                    }
                }
                Up::Body(body) => {
                    let is_in_pieces = matches!(body, Body::InPieces(_));
                    let taken = body.takes(&mut data, |part| {
                        if is_in_pieces {
                            piece(&mut sent, part);
                        } else {
                            sent.extend_from_slice(part);
                        }
                    });
                    match taken {
                        Ok(false) => {}
                        Ok(true) => {
                            if is_in_pieces {
                                sent.extend_from_slice(b"0\r\n\r\n");
                            }
                            self.up = Up::Head(Vec::new());
                        }
                        Err(()) => self.is_raw(),
                    }
                }
                Up::Changed(body, text) => {
                    let taken = body.takes(&mut data, |part| text.extend_from_slice(part));
                    let is_all = taken != Ok(false);
                    let to = if is_all {
                        text.len()
                    } else {
                        self.names.sure(text)
                    };
                    piece(&mut sent, &self.names.undone(&text[..to]));
                    text.drain(..to);
                    match taken {
                        Ok(false) => {}
                        Ok(true) => {
                            sent.extend_from_slice(b"0\r\n\r\n");
                            self.up = Up::Head(Vec::new());
                        }
                        Err(()) => self.is_raw(),
                    }
                }
                Up::Held {
                    head,
                    text,
                    left,
                    room,
                } => {
                    text.extend_from_slice(cut(&mut data, left));
                    if *left == 0 {
                        self.leaving.extend(room.take());
                        let (head, text) = (std::mem::take(head), std::mem::take(text));
                        self.sends(&head, &text, &mut sent);
                    }
                }
            }
        }
        sent
    }

    fn sends(&mut self, head: &[u8], text: &[u8], sent: &mut Vec<u8>) {
        let text = self.names.undone(text).into_owned();
        let length = format!("Content-Length: {}", text.len());
        if let Some(head) = Head::read(&signs(head)) {
            let written = head.written(head.first, &["content-length"], &[&length]);
            sent.extend_from_slice(&written);
        }
        sent.extend_from_slice(&text);
        self.up = Up::Head(Vec::new());
    }

    fn asks(&mut self, whole: &[u8], sent: &mut Vec<u8>) {
        let undone = self.names.undone(whole).into_owned();
        let read = signs(&undone);
        let head = Head::read(&read);
        let Some((head, Ok(body))) = head.and_then(|head| {
            let body = head.body();
            (self.asked.len() < MOST_ASKED).then_some((head, body))
        }) else {
            sent.extend_from_slice(&undone);
            return self.is_raw();
        };
        self.asked.push_back(head.first.starts_with("HEAD "));
        // Nobody hears here any more whether the server agrees.
        let is_other = matches!(self.down, Down::Raw) && head.field("upgrade").is_some();
        // An answer that is packed could not be read here.
        let head_only = head.written(head.first, &["accept-encoding"], &[]);
        let room = |length: u64| {
            let permits = u32::try_from(length / PERMIT + 1).ok()?;
            Arc::clone(&self.room).try_acquire_many_owned(permits).ok()
        };
        match body {
            Some(Body::After(length @ 1..=LONGEST_SENT))
                if head.may_change()
                    && let room = room(length)
                    && (length <= SMALL || room.is_some()) =>
            {
                self.up = Up::Held {
                    head: head_only,
                    text: Vec::new(),
                    left: length,
                    room,
                };
            }
            Some(body @ Body::InPieces(_)) if head.may_change() => {
                sent.extend_from_slice(&head_only);
                self.up = Up::Changed(body, Vec::new());
            }
            None | Some(Body::After(0)) => {
                sent.extend_from_slice(&head_only);
                self.up = if is_other {
                    Up::Raw
                } else {
                    Up::Head(Vec::new())
                };
            }
            Some(body) => {
                sent.extend_from_slice(&head_only);
                self.up = Up::Body(body);
            }
        }
    }

    fn down(&mut self, mut data: &[u8]) -> Vec<u8> {
        let mut sent = Vec::new();
        while !data.is_empty() {
            match &mut self.down {
                Down::Raw => {
                    sent.extend_from_slice(data);
                    break;
                }
                Down::Head(head) => {
                    if takes_head(head, &mut data) {
                        let head = std::mem::take(head);
                        self.answers(&head, &mut sent);
                    } else if head.len() > LONGEST_ANSWER {
                        sent.append(head);
                        self.down = Down::Raw;
                    }
                }
                Down::Body(body) => {
                    let is_in_pieces = matches!(body, Body::InPieces(_));
                    let taken = body.takes(&mut data, |part| {
                        if is_in_pieces {
                            piece(&mut sent, part);
                        } else {
                            sent.extend_from_slice(part);
                        }
                    });
                    self.down_is(taken, is_in_pieces, &mut sent);
                }
                Down::Text(body, text, is_in_pieces) => {
                    let (names, is_in_pieces) = (&self.names, *is_in_pieces);
                    let mut say = |part: &[u8]| {
                        if is_in_pieces {
                            piece(&mut sent, part);
                        } else {
                            sent.extend_from_slice(part);
                        }
                    };
                    let taken =
                        body.takes(&mut data, |part| say(&text.goes_on(names, part, false)));
                    if taken == Ok(true) {
                        say(&text.goes_on(names, b"", true));
                    }
                    self.down_is(taken, is_in_pieces, &mut sent);
                }
            }
        }
        sent
    }

    fn down_is(&mut self, taken: Result<bool, ()>, is_in_pieces: bool, sent: &mut Vec<u8>) {
        match taken {
            Ok(false) => {}
            Ok(true) => {
                if is_in_pieces {
                    sent.extend_from_slice(b"0\r\n\r\n");
                }
                self.down = Down::Head(Vec::new());
            }
            Err(()) => self.down = Down::Raw,
        }
    }

    fn answers(&mut self, whole: &[u8], sent: &mut Vec<u8>) {
        let done = self.names.done(whole, (0, whole.len()), Text::Head);
        let read = signs(&done);
        let head = Head::read(&read).and_then(|head| {
            let code: u16 = head
                .first
                .strip_prefix("HTTP/1.")?
                .get(2..5)?
                .parse()
                .ok()?;
            Some((code, head.body().ok()?, head.first.get(8..)?, head))
        });
        let Some((code, body, says, head)) = head else {
            sent.extend_from_slice(&done);
            self.down = Down::Raw;
            return;
        };
        // One before the answer itself.
        if (100..200).contains(&code) && code != 101 {
            sent.extend_from_slice(&done);
            return;
        }
        let is_empty = { self.asked.pop_front() }.unwrap_or_default();
        if code == 101 {
            sent.extend_from_slice(&done);
            // Nothing of a request is held: the page waits for this.
            return self.is_raw();
        }
        if is_empty || matches!(code, 204 | 304) || matches!(body, Some(Body::After(0))) {
            sent.extend_from_slice(&done);
            return;
        }
        let body = body.unwrap_or(Body::WithConnection);
        if code == 206 || !head.has_text() {
            sent.extend_from_slice(&done);
            self.down = Down::Body(body);
            return;
        }
        // Its length is another one, which nobody knows yet.
        let is_in_pieces = !matches!(body, Body::WithConnection);
        if is_in_pieces {
            let first = format!("HTTP/1.1{says}");
            let is_old = !head.first.starts_with("HTTP/1.1") && head.field("connection").is_none();
            let more = ["Transfer-Encoding: chunked", "Connection: close"];
            let more = &more[..if is_old { 2 } else { 1 }];
            let but = ["content-length", "transfer-encoding"];
            sent.extend_from_slice(&head.written(&first, &but, more));
        } else {
            sent.extend_from_slice(&done);
        }
        self.down = Down::Text(body, Changed::default(), is_in_pieces);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> StandIn {
        let names = StandIn::new(0);
        assert_eq!(&*names.0, "talia-aaaaaaaa");
        names
    }

    /// `LO` is short for the other name.
    fn long(text: &str) -> String {
        text.replace("LO", "talia-aaaaaaaa.localhost")
    }

    fn talks(up: &[&str], down: &[&str]) -> (String, String) {
        let talk = Talk::new(names(), sent_room());
        let text = |all: Vec<Vec<u8>>| String::from_utf8(all.concat()).expect("a text");
        let up = up
            .iter()
            .map(|part| talk.up(long(part).as_bytes()))
            .collect();
        let mut heard: Vec<_> = down.iter().map(|part| talk.down(part.as_bytes())).collect();
        heard.push(talk.ends());
        (text(up), text(heard))
    }

    /// The body of an answer in pieces.
    fn whole(answer: &str) -> String {
        let (_, mut rest) = answer.split_once("\r\n\r\n").expect("a head");
        let mut all = String::new();
        loop {
            let (length, more) = rest.split_once("\r\n").expect("a length");
            let length = usize::from_str_radix(length, 16).expect("a number");
            if length == 0 {
                assert_eq!(more, "\r\n");
                return all;
            }
            all.push_str(&more[..length]);
            rest = more[length..].strip_prefix("\r\n").expect("an end");
        }
    }

    #[test]
    fn an_address_has_another_name_for_the_engine_and_its_own_for_the_person() {
        let names = StandIn::new(0x0123_4567_89ab_cdef << 64);
        for (own, other) in [
            ("http://localhost:3000/a?b#c", ""),
            ("http://localhost.:3000/", ""),
            ("http://app.localhost:3000/", "app."),
            ("http://127.0.0.1:3000/", "ip-127-0-0-1."),
            ("http://0.0.0.0:3000/", "ip-0-0-0-0."),
            ("http://[::1]:3000/", "ip6."),
        ] {
            let there = names.address(own).expect(own);
            let url = Url::parse(&there).expect("an address");
            assert_eq!(
                url.host_str(),
                Some(&*format!("{other}{}.localhost", names.0)),
                "{own}"
            );
            assert_eq!(url.port(), Some(3000));
            assert_eq!(names.address(&there), None, "it is there already");
            assert_eq!(
                names.shown(&there),
                Some(own.replace("localhost.:", "localhost:"))
            );
            let blob = names.shown(&format!("blob:{there}"));
            assert_eq!(
                blob,
                Some(format!("blob:{}", own.replace("localhost.:", "localhost:")))
            );
        }
        for none in [
            "https://localhost/",
            "http://example.com/",
            "http://ip6-localhost/",
            "http://[::ffff:127.0.0.1]/",
            "about:blank",
        ] {
            assert_eq!(names.address(none), None, "{none}");
            assert_eq!(names.shown(none), None, "{none}");
        }
        // The name of another profile's, and one that only ends in it.
        for other in [
            "talia-aaaaaaaa.localhost",
            &format!("x{}.localhost", names.0),
            "localhost",
        ] {
            assert_eq!(names.host(other), None, "{other}");
        }
    }

    /// A page writes the address, and can put the host behind any number of other signs.
    #[test]
    fn where_an_address_leads_is_seen_however_long_it_is() {
        let names = names();
        for length in [0, 1, 16_384, 100_000] {
            let user = "a".repeat(length);
            let own = names.leads(&format!("http://{user}@localhost:5432/x"));
            assert!(matches!(own, Lead::Under(there) if there.ends_with(&long("LO:5432/x"))));
            let there = names.leads(&format!("http://{user}@{}/x", long("LO:5432")));
            assert_eq!(there, Lead::There);
            let tls = names.leads(&format!("https://{user}@127.0.0.1/"));
            assert_eq!(tls, Lead::Nowhere);
            let site = names.leads(&format!("http://{user}@example.com/localhost"));
            assert_eq!(site, Lead::Elsewhere);
        }
        assert_eq!(names.leads("http://localhost:99999/"), Lead::Nowhere);
        assert_eq!(names.leads("about:blank"), Lead::Elsewhere);
    }

    #[test]
    fn a_download_is_led_to_the_server_only_from_there() {
        let names = names();
        let (there, site) = (&*long("http://LO:3000/a"), "https://example.com/a");
        assert!(names.follows(site, site, "https://example.org/"));
        assert!(names.follows(there, there, there));
        assert!(names.follows(there, there, site));
        for (first, from) in [(site, site), (there, site), (site, there), (there, "")] {
            assert!(!names.follows(first, from, there), "{first} {from}");
        }
        for to in [
            "http://localhost:5432/",
            &format!("http://{}@localhost:5432/", "a".repeat(20_000)),
            "https://127.0.0.1/",
            "ftp://localhost/",
            "ftp://example.com/",
            "file:///etc/passwd",
            "data:text/plain,a",
            "",
        ] {
            assert!(!names.follows(site, site, to), "{to}");
            assert!(!names.follows(there, there, to), "{to}");
        }
    }

    #[test]
    fn the_server_hears_its_own_name() {
        let (up, _) = talks(
            &[
                "GET /a?to=http%3A%2F%2FLO%3A3000 HTTP/1.1\r\nHost: LO:3000\r\nAccept-Encoding: gzip\r\n\
               Origin: http://LO:3000\r\nReferer: http://ip-127-0-0-1.LO:3000/x\r\nX: http://ip6.LO, app.LO\r\n\r\n",
            ],
            &[],
        );
        assert_eq!(
            up,
            "GET /a?to=http%3A%2F%2Flocalhost%3A3000 HTTP/1.1\r\nHost: localhost:3000\r\n\
             Origin: http://localhost:3000\r\nReferer: http://127.0.0.1:3000/x\r\nX: http://[::1], app.localhost\r\n\r\n"
        );
    }

    #[test]
    fn a_text_that_a_page_sends_has_the_length_it_has_then() {
        let body = long(r#"{"back":"http://LO:3000/"}"#);
        let head = format!(
            "POST / HTTP/1.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        let (one, two) = body.split_at(20);
        let next = "GET /next HTTP/1.1\r\nHost: LO\r\n\r\n";
        let (up, _) = talks(&[&head, one, two, next], &[]);
        let sent = r#"{"back":"http://localhost:3000/"}"#;
        assert_eq!(
            up,
            format!(
                "POST / HTTP/1.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{sent}\
                 GET /next HTTP/1.1\r\nHost: localhost\r\n\r\n",
                sent.len()
            )
        );
        // What is packed, or says how long its strings are, goes as it is.
        for kind in [
            "Content-Type: application/grpc-web+proto",
            "Content-Type: text/plain\r\nContent-Encoding: gzip",
        ] {
            let ask = long(&format!(
                "PUT / HTTP/1.1\r\n{kind}\r\nContent-Length: 24\r\n\r\nLO"
            ));
            assert_eq!(talks(&[&ask], &[]).0, ask);
        }
        let ask = "POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n";
        assert_eq!(
            talks(&[ask, "GET / HTTP/1.1\r\nHost: LO\r\n\r\n"], &[]).0,
            format!("{ask}GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
        );
    }

    /// The bodies of a request that was sent in pieces.
    fn sent(talk: &Talk, head: &str, body: &[u8], size: usize) -> Vec<u8> {
        let mut all = talk.up(format!("POST / HTTP/1.1\r\n{head}\r\n\r\n").as_bytes());
        for part in body.chunks(size) {
            all.extend(talk.up(part));
        }
        let at = find(&all, b"\r\n\r\n").expect("a head") + 4;
        let head = String::from_utf8(all[..at].to_vec()).expect("a text");
        let mut rest = &all[at..];
        if !head.contains("chunked") {
            assert!(head.contains(&format!("Content-Length: {}\r\n", rest.len())));
            return rest.to_vec();
        }
        assert!(!head.contains("Content-Length"));
        let (mut body, mut heard) = (Body::InPieces(Pieces::Length(Vec::new())), Vec::new());
        let ends = body.takes(&mut rest, |part| heard.extend_from_slice(part));
        assert_eq!((ends, rest), (Ok(true), &b""[..]));
        heard
    }

    /// A file that a page was given and saves is the file that was there.
    #[test]
    fn what_a_page_saves_is_what_was_there() {
        let names = names();
        let file = br#"{"\u00e9":"http://localhost:8888/","b":"http://127.0.0.1:1","c":"ws://app.localhost"}"#;
        let given = names.done(file, (0, file.len()), Text::Body);
        assert!(given.len() > file.len() + 40);
        for kind in [
            "application/json",
            "multipart/form-data; boundary=x",
            "application/octet-stream",
            "application/x-ndjson",
        ] {
            let talk = Talk::new(names.clone(), sent_room());
            let head = format!("Content-Type: {kind}\r\nContent-Length: {}", given.len());
            assert_eq!(sent(&talk, &head, &given, 7), file, "{kind}");
            // Where it comes in pieces, however it is cut.
            let mut pieces = Vec::new();
            for part in given.chunks(11) {
                piece(&mut pieces, part);
            }
            pieces.extend_from_slice(b"0\r\n\r\n");
            let head = format!("Content-Type: {kind}\r\nTransfer-Encoding: chunked");
            for size in 1..pieces.len() {
                let talk = Talk::new(names.clone(), sent_room());
                assert_eq!(sent(&talk, &head, &pieces, size), file, "{kind} {size}");
            }
        }
        for says_more in [
            "Content-Range: bytes 0-9/100",
            "Upload-Offset: 7",
            "X-Amz-Checksum-Crc32: aaaa",
            "Expect: 100-continue",
        ] {
            let talk = Talk::new(names.clone(), sent_room());
            let head = format!("{says_more}\r\nContent-Length: {}", given.len());
            assert_eq!(sent(&talk, &head, &given, 7), given);
        }
    }

    /// Nobody can have the app hold more, and what is not held keeps the length that was said.
    #[test]
    fn there_is_room_for_so_much() {
        let names = names();
        let (given, file) = (
            b"\"http://talia-aaaaaaaa.localhost\"",
            b"\"http://localhost\"",
        );
        let times = |length: u64| usize::try_from(length).expect("a length") / given.len();
        let room = sent_room();
        let all = room.available_permits();
        let sends = |talk: &Talk, times: usize| {
            let head = format!("Content-Length: {}", given.len() * times);
            sent(talk, &head, &given.repeat(times), 65_536)
        };
        let talk = Talk::new(names.clone(), Arc::clone(&room));
        let too_large = times(LONGEST_SENT) + 1;
        assert!(sends(&talk, too_large) == given.repeat(too_large));
        assert_eq!(room.available_permits(), all);

        // It is held until it is sent, not only until it is whole.
        let large = times(LONGEST_SENT) - 1;
        assert!(sends(&talk, large) == file.repeat(large));
        assert!(room.available_permits() <= all / 2);
        let second = Talk::new(names.clone(), Arc::clone(&room));
        assert!(sends(&second, large) == file.repeat(large));
        let third = Talk::new(names, Arc::clone(&room));
        assert!(sends(&third, large) == given.repeat(large));
        // Something small is always as it was.
        assert_eq!(sends(&third, 1), file);
        talk.sent();
        assert!(sends(&third, large) == file.repeat(large));
        // Also one that breaks off.
        drop((second, third));
        talk.up(b"POST / HTTP/1.1\r\nContent-Length: 9999999\r\n\r\n...");
        assert!(room.available_permits() < all);
        drop(talk);
        assert_eq!(room.available_permits(), all);
    }

    #[test]
    fn a_head_need_not_be_utf_8() {
        let talk = Talk::new(names(), sent_room());
        let ask = [&b"GET / HTTP/1.1\r\nX-Name: \xe9\xa0\r\n\r\n"[..]].concat();
        assert_eq!(talk.up(&ask), ask);
        let next = long("GET / HTTP/1.1\r\nHost: LO\r\n\r\n");
        assert_eq!(
            talk.up(next.as_bytes()),
            b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n"
        );
        // Nor what HTTP has it be.
        let odd = b"HTTP/1.\xe9200 OK\r\nContent-Type: text/html\r\nContent-Length: 1\r\n\r\na";
        assert_eq!(Talk::new(names(), sent_room()).down(odd), odd);
        let answer = b"HTTP/1.1 200 \xe9\r\nX-Name: \xe9\r\nContent-Length: 0\r\n\r\n";
        assert_eq!(talk.down(answer), answer);
        let answer = talk.down(b"HTTP/1.1 302 x\r\nLocation: http://localhost/\r\n\r\n");
        assert_eq!(
            answer,
            long("HTTP/1.1 302 x\r\nLocation: http://LO/\r\n\r\n").as_bytes()
        );
    }

    /// As WebKit reads them: without regard to upper and lower case, the last that fits counts.
    #[test]
    fn no_page_but_one_of_there_gets_anything_from_localhost() {
        let rules: serde_json::Value = serde_json::from_str(&rules()).expect("rules");
        let fits = |pattern: &serde_json::Value, url: &str| {
            let pattern = format!("(?i){}", pattern.as_str().expect("a pattern"));
            regex::Regex::new(&pattern).expect(&pattern).is_match(url)
        };
        let is_let = |url: &str, page: &str| {
            let mut is = true;
            for rule in rules.as_array().expect("a list") {
                let trigger = &rule["trigger"];
                let top = trigger["if-top-url"].as_array();
                if fits(&trigger["url-filter"], url)
                    && top.is_none_or(|all| all.iter().any(|one| fits(one, page)))
                {
                    is = rule["action"]["type"] == "ignore-previous-rules";
                }
            }
            is
        };
        let there = long("http://LO:3000/a");
        let site = "https://example.com/?http://talia-aaaaaaaa.localhost/";
        for own in [
            "http://localhost/",
            "http://LOCALHOST:3000/a",
            "https://localhost./",
            "http://me:word@localhost:1/",
            "ws://app.localhost:3000/",
            "http://app.localhost../",
            "http://localhost.localdomain/",
            "http://ip6-localhost/",
            "http://127.0.0.1:3000/",
            "http://127.1.2.3/",
            "http://0.0.0.0:3000/",
            "http://[::1]:3000/",
            "http://[::]/",
            "http://[::ffff:7f00:1]/",
            "http://[::ffff:0:0]/",
        ] {
            assert!(!is_let(own, &there), "{own}");
            assert!(!is_let(own, site), "{own}");
        }
        for other in [
            "http://LO:3000/",
            "ws://app.LO:1/",
            "http://ip-127-0-0-1.LO/",
        ] {
            let other = long(other);
            assert!(is_let(&other, &there), "{other}");
            assert!(is_let(&other, &other), "{other}");
            assert!(!is_let(&other, site), "{other}");
            assert!(!is_let(&other, "http://localhost/"), "{other}");
        }
        for foreign in [
            "https://example.com/",
            "https://localhost.example.com/",
            "https://mylocalhost/",
            "https://example.com/?to=http://localhost/",
            "https://example.com/@localhost/",
            "http://128.0.0.1/",
        ] {
            assert!(is_let(foreign, site), "{foreign}");
            assert!(is_let(foreign, &there), "{foreign}");
        }
    }

    const ASK: &str = "GET / HTTP/1.1\r\n\r\n";

    #[test]
    fn the_page_hears_the_other_name() {
        let body = r#"<a href="http://localhost:3000/x">localhost:3000</a><script>
            const localhost = 'localhost', to = "ws://127.0.0.1:1", ip = `http:\/\/[::1]:2`;
            if (location.hostname === "localhost" || /mylocalhost/) x("http://app.localhost", "localhost.example.com",
            "127.0.0.10", "?a=http%3A%2F%2Flocalhost%3A1", 'a@localhost.', "http:\u002F\u002Flocalhost:3000")</script>"#;
        let expected = long(
            r#"<a href="http://LO:3000/x">localhost:3000</a><script>
            const localhost = 'LO', to = "ws://ip-127-0-0-1.LO:1", ip = `http:\/\/ip6.LO:2`;
            if (location.hostname === "LO" || /mylocalhost/) x("http://app.LO", "localhost.example.com",
            "127.0.0.10", "?a=http%3A%2F%2FLO%3A1", 'a@LO.', "http:\u002F\u002FLO:3000")</script>"#,
        );
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nLocation: http://localhost:3000/\r\n\
             Set-Cookie: a=b; Domain=localhost\r\nContent-Security-Policy: connect-src *.localhost:* localhost:1 'self'\r\n\
             Access-Control-Allow-Origin: http://127.0.0.1:3000\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        let (_, down) = talks(&[ASK], &[&head, body]);
        let (heard, _) = down.split_once("\r\n\r\n").expect("a head");
        assert_eq!(
            heard,
            long(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nLocation: http://LO:3000/\r\n\
                 Set-Cookie: a=b; Domain=LO\r\nContent-Security-Policy: connect-src *.LO:* LO:1 'self'\r\n\
                 Access-Control-Allow-Origin: http://ip-127-0-0-1.LO:3000\r\nTransfer-Encoding: chunked"
            )
        );
        assert_eq!(whole(&down), expected);
        // However it is cut.
        for size in [1, 2, 7, 50] {
            let all = format!("{head}{body}");
            let parts: Vec<_> = { all.as_bytes().chunks(size) }
                .map(|part| std::str::from_utf8(part).expect("plain"))
                .collect();
            assert_eq!(whole(&talks(&[ASK], &parts).1), expected, "{size}");
            let mut pieces = String::new();
            for part in &parts {
                pieces.push_str(&format!("{:x};x=y\r\n{part}\r\n", part.len()));
            }
            let head =
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nTransfer-Encoding: chunked\r\n\r\n";
            let pieces = pieces + "0\r\nA: b\r\n\r\n";
            let heard = whole(&talks(&[ASK], &[head, &pieces]).1);
            assert!(heard.ends_with(&expected), "{size}");
        }
    }

    #[test]
    fn nothing_waits_that_can_be_no_name() {
        let talk = Talk::new(names(), sent_room());
        talk.up(ASK.as_bytes());
        talk.down(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n");
        assert_eq!(talk.down(b"data: one l"), b"data: one l");
        assert_eq!(talk.down(b"\ndata: \"lo"), b"\ndata: \"");
        assert_eq!(talk.down(b"ng"), b"long");
        assert_eq!(talk.down(b" http://local"), b" http://");
        assert_eq!(talk.ends(), b"local");
    }

    #[test]
    fn an_answer_ends_where_the_next_begins() {
        let old = "HTTP/1.0 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\n\r\nok";
        assert_eq!(
            talks(&[ASK], &[old]).1,
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n\
             2\r\nok\r\n0\r\n\r\n"
        );
        // HEAD, then one without a body, one that is no text, and one after another that came before.
        let head = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 9\r\n\r\n";
        let none = "HTTP/1.1 304 Not Modified\r\nLocation: localhost\r\n\r\n";
        let picture =
            "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: 11\r\n\r\n\"localhost\"";
        let early = "HTTP/1.1 103 Early Hints\r\nLink: http://localhost/a\r\n\r\n";
        let error = "HTTP/1.1 500 No\r\nContent-Length: 0\r\n\r\n";
        let (_, down) = talks(
            &["HEAD / HTTP/1.1\r\n\r\n", ASK, ASK, ASK],
            &[&[head, none, picture, early, error].concat()],
        );
        let none = none.replace("localhost", &long("LO"));
        let early = early.replace("localhost", &long("LO"));
        assert_eq!(down, [head, &none, picture, &early, error].concat());
    }

    #[test]
    fn what_is_no_http_goes_as_it_is() {
        let tls = "\u{16}\u{3}\u{1} LO \"localhost\"";
        assert_eq!(
            talks(&[tls, "LO"], &["\"localhost\""]),
            (long(&format!("{tls}LO")), "\"localhost\"".to_owned())
        );
        let up = "GET /ws HTTP/1.1\r\nHost: LO\r\nUpgrade: websocket\r\n\r\n";
        let taken = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n";
        let talk = Talk::new(names(), sent_room());
        talk.up(long(up).as_bytes());
        assert_eq!(
            talk.down(format!("{taken}\"localhost\"").as_bytes()),
            format!("{taken}\"localhost\"").as_bytes()
        );
        assert_eq!(
            talk.up(b"\x01talia-aaaaaaaa.localhost"),
            b"\x01talia-aaaaaaaa.localhost"
        );
        // Two lengths: nobody here says which is right.
        let two = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\n\"localhost\"";
        assert_eq!(talks(&[ASK], &[two]).1, two);
        // A head without an end is not kept.
        let talk = Talk::new(names(), sent_room());
        let sent: usize = (0..100).map(|_| talk.up(&[b'A'; 1024]).len()).sum();
        assert_eq!(sent, 100 * 1024);
    }
}
