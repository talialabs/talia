//! The built web app (`http.ts:982-1251`).

use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::http::{HeaderMap, StatusCode, header};
use serde::Deserialize;
use talia_prims::DateTimeUtc;

use crate::mime;
use crate::packed::Version;
use crate::reply::{Body, Reply};

#[derive(Deserialize)]
struct ManifestEntry {
    file: String,
    #[serde(default)]
    css: Vec<String>,
    #[serde(default)]
    assets: Vec<String>,
}

/// The files Vite named after their content, which therefore never change.
/// Read once, as upstream reads it when the server starts.
pub(crate) async fn immutable_files(root: &Path) -> HashSet<String> {
    let Ok(text) = tokio::fs::read(root.join(".vite/manifest.json")).await else {
        return HashSet::new();
    };
    let Ok(manifest) = serde_json::from_slice::<HashMap<String, ManifestEntry>>(&text) else {
        tracing::warn!("the web app's build manifest does not parse");
        return HashSet::new();
    };
    manifest
        .into_values()
        .flat_map(|entry| {
            std::iter::once(entry.file)
                .chain(entry.css)
                .chain(entry.assets)
        })
        .collect()
}

/// `assets/<name>-<8 characters>.<extension>`.
fn hashed_name(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("assets/") else {
        return false;
    };
    // `.+-[\w-]{8}\.[^/]+$`: any dot may end the hash.
    let bytes = rest.as_bytes();
    bytes.iter().enumerate().any(|(dot, byte)| {
        *byte == b'.'
            && dot >= 10
            && bytes[dot - 9] == b'-'
            && bytes[dot - 8..dot]
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            && dot + 1 < bytes.len()
            && !bytes[dot + 1..].contains(&b'/')
    })
}

/// `path.normalize` for a relative POSIX path.
pub(crate) fn normalize(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|last| *last != "..") => {
                parts.pop();
            }
            ".." if path.starts_with('/') => {}
            other => parts.push(other),
        }
    }
    let mut out = parts.join("/");
    if path.starts_with('/') {
        out.insert(0, '/');
    }
    if out.is_empty() {
        out.push('.');
    }
    if path.ends_with('/') && !out.ends_with('/') {
        out.push('/');
    }
    out
}

fn invalid() -> Reply {
    Reply::text(StatusCode::BAD_REQUEST, "Invalid static file path")
}

struct Found {
    path: PathBuf,
    relative: String,
    id: (u64, u64),
    changed: (i64, i64),
    len: u64,
    modified: SystemTime,
}

async fn file(root: &Path, relative: &str) -> Option<Found> {
    let path = root.join(relative);
    let meta = tokio::fs::metadata(&path).await.ok()?;
    meta.is_file().then(|| Found {
        relative: relative.to_owned(),
        id: (meta.dev(), meta.ino()),
        changed: (meta.ctime(), meta.ctime_nsec()),
        len: meta.len(),
        modified: meta.modified().unwrap_or(UNIX_EPOCH),
        path,
    })
}

/// `W/"<size>-<milliseconds>"`, both in hex (`http.ts:1150`).
pub(crate) fn weak_etag(len: u64, modified: SystemTime) -> String {
    let millis = modified
        .duration_since(UNIX_EPOCH)
        .map_or(0, |age| age.as_millis());
    format!("W/\"{len:x}-{millis:x}\"")
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn whole_seconds(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |age| i64::try_from(age.as_secs()).unwrap_or(0))
}

/// `Date.prototype.toUTCString`.
pub(crate) fn http_date(time: SystemTime) -> String {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let seconds = whole_seconds(time);
    let Some(at) = DateTimeUtc::from_millis(seconds.saturating_mul(1000)) else {
        return String::new();
    };
    // `2026-01-02T03:04:05.000Z`; 1 January 1970 was a Thursday.
    let iso = at.format_iso();
    let day = DAYS[usize::try_from((seconds / 86_400 + 4) % 7).unwrap_or(0)];
    let month = iso[5..7].parse::<usize>().unwrap_or(1);
    let month = MONTHS[month.clamp(1, 12) - 1];
    format!(
        "{day}, {} {month} {} {} GMT",
        &iso[8..10],
        &iso[0..4],
        &iso[11..19]
    )
}

/// An HTTP date of the form [`http_date`] writes, in seconds.
fn parse_http_date(text: &str) -> Option<i64> {
    let mut words = text.split_whitespace().skip(1);
    let (day, month, year, time) = (words.next()?, words.next()?, words.next()?, words.next()?);
    if words.next()? != "GMT" {
        return None;
    }
    let month = MONTHS.iter().position(|name| *name == month)? + 1;
    let day: u32 = day.parse().ok()?;
    let at = DateTimeUtc::parse(&format!("{year}-{month:02}-{day:02}T{time}Z"))?;
    Some(at.millis().div_euclid(1000))
}

/// Weak comparison against each member of `If-None-Match`.
pub(crate) fn matches_etag(header: Option<&str>, etag: &str) -> bool {
    let strip = |tag: &str| tag.trim().trim_start_matches("W/").to_owned();
    header.is_some_and(|header| {
        header
            .split(',')
            .any(|tag| tag.trim() == "*" || strip(tag) == strip(etag))
    })
}

/// A `GET` or `HEAD` no other route took. `pathname` is as the URL parser
/// leaves it: dot segments resolved, nothing percent-decoded.
pub(crate) async fn serve(
    root: &Path,
    immutable: &HashSet<String>,
    pathname: &str,
    request: &HeaderMap,
) -> Reply {
    let pathname = if pathname == "/" {
        "/index.html"
    } else {
        pathname
    };
    let relative = pathname.trim_start_matches('/');
    let normalized = normalize(relative);
    let normalized = normalized.trim_start_matches('/');
    if relative.starts_with("..")
        || normalized.starts_with("..")
        || normalized.is_empty()
        || normalized.contains('\0')
    {
        return invalid();
    }
    let has_extension = Path::new(normalized).extension().is_some();
    let wanted = if has_extension {
        normalized.to_owned()
    } else {
        normalize(&format!("{normalized}/index.html"))
    };
    let found = match file(root, &wanted).await {
        Some(found) => found,
        None => match file(root, "index.html").await {
            Some(found) => found,
            None => return Reply::not_found(),
        },
    };

    let kind = mime::static_file(&found.relative);
    let html = kind.starts_with("text/html");
    let forever = !html && hashed_name(&found.relative) && immutable.contains(&found.relative);
    let etag = weak_etag(found.len, found.modified);
    let mut reply = Reply::empty(StatusCode::OK);
    reply.set(
        header::CACHE_CONTROL,
        if forever {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        },
    );
    reply.set(header::CONTENT_TYPE, kind);
    if html {
        reply.set(header::CONTENT_SECURITY_POLICY, "frame-ancestors 'none'");
        reply.set(header::X_FRAME_OPTIONS, "DENY");
    } else {
        let modified = http_date(found.modified);
        reply.set(header::ETAG, &etag);
        reply.set(header::LAST_MODIFIED, &modified);
        let value = |name| request.get(name).and_then(|v| v.to_str().ok());
        let unchanged = match value(header::IF_NONE_MATCH) {
            Some(tags) => matches_etag(Some(tags), &etag),
            None => value(header::IF_MODIFIED_SINCE)
                .and_then(parse_http_date)
                .zip(parse_http_date(&modified))
                .is_some_and(|(since, modified)| modified <= since),
        };
        if unchanged {
            reply.status = StatusCode::NOT_MODIFIED;
            reply.headers.remove(header::CONTENT_TYPE);
            reply.set(header::VARY, "Accept-Encoding");
            return reply;
        }
    }
    // A deployment can keep a page's size and time and change the names in it
    // (`validators`), but not when the file itself was last changed.
    let (seconds, nanos) = found.changed;
    reply.version = Some(Version {
        file: found.id,
        stamp: format!("{etag} {seconds}.{nanos}"),
    });
    reply.body = Body::File {
        path: found.path,
        offset: 0,
        len: found.len,
    };
    reply
}
