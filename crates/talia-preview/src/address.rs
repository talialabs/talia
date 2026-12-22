//! Which addresses the preview may open: upstream's `normalizePreviewUrl`
//! (`packages/shared/src/preview.ts`). Everything a person types and an agent
//! passes goes through [`normalize`] before the browser sees it, so only
//! `http` and `https` come out. A page may itself go on to other addresses; the
//! browser's own rules decide those (no `file:` from a web page).

use std::sync::LazyLock;

use regex::Regex;
use url::Url;

/// Why an address was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Empty,
    Parse,
    UnsupportedProtocol,
}

impl Reason {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::Parse => "parse",
            Self::UnsupportedProtocol => "unsupported-protocol",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error(
    "Invalid preview URL ({}{}; input length {input_length}). Use an http(s) URL or a schemeless host such as localhost:5173. With preview_open, omit url when creating a new tab to open a blank tab.",
    reason.as_str(),
    protocol.as_deref().map(|p| format!(": {p}")).unwrap_or_default()
)]
pub struct AddressError {
    /// The length as JavaScript counts it.
    pub input_length: usize,
    pub reason: Reason,
    pub protocol: Option<String>,
}

const KNOWN_NON_WEB_SCHEMES: [&str; 14] = [
    "about:",
    "blob:",
    "chrome:",
    "data:",
    "file:",
    "ftp:",
    "javascript:",
    "mailto:",
    "sms:",
    "ssh:",
    "tel:",
    "view-source:",
    "ws:",
    "wss:",
];

fn pattern(source: &str) -> Regex {
    Regex::new(source).expect("the pattern is fixed")
}

static SCHEME: LazyLock<Regex> = LazyLock::new(|| pattern("^([A-Za-z][A-Za-z0-9+.-]*):"));
static LOOPBACK_PREFIX: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)^(?:localhost|127\.0\.0\.1|0\.0\.0\.0|\[::1?\])(?::|/|$)"));
static SCHEME_WITH_AUTHORITY: LazyLock<Regex> =
    LazyLock::new(|| pattern("(?i)^(?:[a-z][a-z0-9+.-]*://|https?:/)"));
static BARE_HOST_PORT: LazyLock<Regex> = LazyLock::new(|| pattern("^[^/?#:@]+:[0-9]+(?:[/?#]|$)"));

/// What `String.prototype.trim` removes.
fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| {
        matches!(
            c,
            '\t' | '\n'
                | '\u{b}'
                | '\u{c}'
                | '\r'
                | ' '
                | '\u{a0}'
                | '\u{feff}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{1680}'
                | '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
        )
    })
}

/// `normalizeHostname`: lower case, without brackets and trailing dots.
fn normalize_hostname(host: &str) -> String {
    let host = host.to_lowercase();
    let host = host.strip_prefix('[').unwrap_or(&host);
    let host = host.strip_suffix(']').unwrap_or(host);
    host.trim_end_matches('.').to_owned()
}

fn is_local_loopback(host: &str) -> bool {
    let host = normalize_hostname(host);
    if host == "localhost" || host == "::1" {
        return true;
    }
    host.parse::<std::net::Ipv4Addr>()
        .is_ok_and(|address| address.octets()[0] == 127)
}

/// RFC 6761 keeps every `*.localhost` name on loopback, and Chromium resolves
/// them there.
pub(crate) fn is_loopback_hostname(hostname: &str) -> bool {
    is_local_loopback(hostname)
        || matches!(hostname, "0.0.0.0" | "::" | "[::]")
        || normalize_hostname(hostname).ends_with(".localhost")
}

fn protocol_of(raw: &str) -> Option<String> {
    let found = SCHEME.captures(raw)?;
    Some(format!("{}:", found[1].to_ascii_lowercase()))
}

/// The address to load for what was typed, or why none.
pub fn normalize(raw: &str) -> Result<String, AddressError> {
    let input_length = raw.encode_utf16().count();
    let error = |reason, protocol| AddressError {
        input_length,
        reason,
        protocol,
    };
    let trimmed = js_trim(raw);
    if trimmed.is_empty() {
        return Err(error(Reason::Empty, None));
    }
    let explicit = protocol_of(trimmed);
    if let Some(protocol) = &explicit
        && KNOWN_NON_WEB_SCHEMES.contains(&protocol.as_str())
    {
        return Err(error(Reason::UnsupportedProtocol, explicit));
    }
    let use_http = LOOPBACK_PREFIX.is_match(trimmed);
    let has_scheme = SCHEME_WITH_AUTHORITY.is_match(trimmed)
        || (matches!(explicit.as_deref(), Some("http:" | "https:"))
            && !BARE_HOST_PORT.is_match(trimmed));
    let candidate = if has_scheme {
        trimmed.to_owned()
    } else {
        format!("{}://{trimmed}", if use_http { "http" } else { "https" })
    };
    let Ok(parsed) = Url::parse(&candidate) else {
        return Err(error(Reason::Parse, protocol_of(&candidate)));
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(error(
            Reason::UnsupportedProtocol,
            Some(format!("{}:", parsed.scheme())),
        ));
    }
    let loopback = is_loopback_hostname(parsed.host_str().unwrap_or(""));
    // Parsed again rather than the scheme swapped, so that an explicit `:443`
    // stays as a port of its own.
    if !has_scheme && !use_http && loopback {
        return match Url::parse(&format!("http://{trimmed}")) {
            Ok(url) => Ok(url.into()),
            Err(_) => Err(error(Reason::Parse, Some("http:".to_owned()))),
        };
    }
    Ok(parsed.into())
}
