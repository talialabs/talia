//! Pictures and videos a source control host gives only to a login
//! (`assets/sourceControlMediaResponse.ts`). The login stays with the host's
//! crate, which makes the requests; this passes on what may be asked and what
//! may come back.

use std::collections::BTreeMap;

use axum::http::{HeaderMap, HeaderName, StatusCode, header};
use talia_kernel::{HostMedia, HostMediaAnswer, HostMediaRequest, HostMediaUrl};
use talia_prims::Clock;

use crate::mime;
use crate::reply::{Body, Reply};

const FORWARDED_REQUEST: [&str; 4] = ["range", "if-range", "if-none-match", "if-modified-since"];
const FORWARDED_304: [&str; 2] = ["etag", "last-modified"];
const FORWARDED_RESPONSE: [&str; 6] = [
    "content-type",
    "content-length",
    "content-range",
    "accept-ranges",
    "etag",
    "last-modified",
];
const SVG_TYPE: &str = "image/svg+xml";
const SVG_POLICY: &str = "default-src 'none'; style-src 'unsafe-inline'; sandbox";
const NO_STORE: &str = "private, no-store";

/// What a signed URL names.
pub(crate) struct Wanted {
    pub url: String,
    pub cwd: String,
    pub repository: Option<String>,
    pub expires_at: i64,
}

fn reply(status: StatusCode) -> Reply {
    let mut reply = Reply::empty(status);
    reply.set(header::CACHE_CONTROL, NO_STORE);
    reply.set(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    reply
}

fn is_media(kind: &str) -> bool {
    let token = |b: u8| b.is_ascii_alphanumeric() || b"_!#$&^.+-".contains(&b);
    kind.split_once('/').is_some_and(|(top, sub)| {
        ["image", "video", "audio"]
            .iter()
            .any(|media| top.eq_ignore_ascii_case(media))
            && !sub.is_empty()
            && sub.bytes().all(token)
    })
}

/// How long the host still lets its bytes be reused. Bytes that never change
/// last as long as the signed URL, unless the host forbids storing them.
fn fresh_seconds(headers: &BTreeMap<String, String>, immutable: bool, elapsed: i64) -> f64 {
    let control = headers.get("cache-control").map_or("", String::as_str);
    let control = control.to_ascii_lowercase();
    let directives = || control.split(',').map(str::trim);
    if directives().any(|part| part == "no-store" || part == "no-cache") {
        return 0.0;
    }
    if immutable {
        return f64::INFINITY;
    }
    let max_age = directives().find_map(|part| {
        let digits = part.strip_prefix("max-age=")?;
        (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
            .then(|| digits.parse::<f64>().ok())?
    });
    let Some(max_age) = max_age else {
        return 0.0;
    };
    let age = headers.get("age").map_or("", |age| age.trim());
    let age = match age {
        "" => Some(0.0),
        age => age.parse::<f64>().ok(),
    };
    // An unreadable Age means the age is unknown, so nothing is fresh.
    match age.filter(|age| age.is_finite() && *age >= 0.0) {
        #[allow(clippy::cast_precision_loss)]
        Some(age) => max_age - age - elapsed as f64,
        None => 0.0,
    }
}

struct Timing<'a> {
    media: &'a HostMediaUrl,
    expires_at: i64,
    requested_at: i64,
}

impl Timing<'_> {
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    fn cache_control(&self, headers: &BTreeMap<String, String>, received_at: i64) -> String {
        let elapsed = (received_at - self.requested_at + 999).div_euclid(1000);
        let left = (self.expires_at - received_at) as f64 / 1000.0;
        let fresh = fresh_seconds(headers, self.media.immutable, elapsed);
        let max_age = left.min(fresh).floor() as i64;
        match max_age > 0 {
            true => format!("private, max-age={max_age}"),
            false => NO_STORE.to_owned(),
        }
    }
}

fn pass_on(to: &mut Reply, from: &BTreeMap<String, String>, names: &[&'static str]) {
    for name in names {
        if let Some(value) = from.get(*name) {
            to.set(HeaderName::from_static(name), value);
        }
    }
}

fn answered(answer: HostMediaAnswer, timing: &Timing<'_>, received_at: i64) -> Reply {
    if answer.status >= 400 {
        // No entity headers: a length with no body behind it holds the
        // connection open.
        let status = match answer.status {
            500.. => StatusCode::BAD_GATEWAY,
            status => StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY),
        };
        return reply(status);
    }
    let cache = timing.cache_control(&answer.headers, received_at);
    if answer.status == 304 {
        let mut unchanged = reply(StatusCode::NOT_MODIFIED);
        pass_on(&mut unchanged, &answer.headers, &FORWARDED_304);
        unchanged.set(header::CACHE_CONTROL, &cache);
        return unchanged;
    }
    let claimed = answer.headers.get("content-type");
    let claimed = claimed.and_then(|value| value.split(';').next());
    let claimed = claimed.unwrap_or_default().trim().to_ascii_lowercase();
    let kind = match is_media(&claimed) {
        true => claimed,
        false => mime::standard(&timing.media.file_name)
            .unwrap_or_default()
            .to_ascii_lowercase(),
    };
    if !is_media(&kind) {
        return reply(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let status = StatusCode::from_u16(answer.status).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut media = reply(status);
    pass_on(&mut media, &answer.headers, &FORWARDED_RESPONSE);
    media.set(header::CONTENT_TYPE, &kind);
    media.set(header::CACHE_CONTROL, &cache);
    if kind == SVG_TYPE {
        media.set(header::CONTENT_SECURITY_POLICY, SVG_POLICY);
    }
    media.body = Body::Stream(answer.body);
    media
}

pub(crate) async fn respond(
    host: Option<&dyn HostMedia>,
    wanted: Wanted,
    request: &HeaderMap,
    clock: &dyn Clock,
) -> Reply {
    let requested_at = clock.now_millis();
    let claimed = host.and_then(|host| Some((host, host.claim(&wanted.url)?)));
    let Some((host, media)) = claimed else {
        return reply(StatusCode::NOT_FOUND);
    };
    let headers = FORWARDED_REQUEST
        .iter()
        .filter_map(|name| {
            let value = request.get(*name)?.to_str().ok()?;
            Some(((*name).to_owned(), value.to_owned()))
        })
        .collect();
    let asked = HostMediaRequest {
        url: wanted.url.clone(),
        headers,
        repository: wanted.repository,
        cwd: wanted.cwd,
    };
    match host.fetch(asked).await {
        Ok(Some(answer)) => {
            let timing = Timing {
                media: &media,
                expires_at: wanted.expires_at,
                requested_at,
            };
            answered(answer, &timing, clock.now_millis())
        }
        // No login for it here: the client loads the address as it would
        // without this server.
        Ok(None) => {
            let mut elsewhere = reply(StatusCode::FOUND);
            elsewhere.set(header::LOCATION, &wanted.url);
            elsewhere
        }
        Err(error) => {
            // The address can carry a token in its query, so it is not logged.
            tracing::warn!(%error, "could not fetch source control media");
            reply(StatusCode::BAD_GATEWAY)
        }
    }
}

#[cfg(test)]
#[path = "host_media_tests.rs"]
mod tests;
