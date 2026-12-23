//! The routes of the guest page (`guest/http.ts`), all below `/api/guest`.
//!
//! They answer without a session of this server, also over the public tunnel.
//! `redeem` takes the invite of the link; every other route takes the cookie
//! that `redeem` gave, and [`Shares`] checks the share it names each time.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::http::request::Parts;
use axum::http::{HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, get, post};
use futures_util::StreamExt as _;
use futures_util::stream::{self, Stream};
use serde_json::Value;
use talia_app::{BodyDeadline, Registry};
use talia_contracts::ChatAttachment;
use talia_prims::Clock;
use talia_prims::js::{slice, trim};
use talia_thread_stream::shared::SharedOptions;
use talia_web::guests;

use crate::refusal::Refusal;
use crate::service::{Events, SHARE_TTL, Shares};
use crate::uploads::{read_redeem, read_submission};

const PREFIX: &str = "/api/guest";
/// Cloudflare closes a stream that is silent for about 100 seconds.
const HEARTBEAT: Duration = Duration::from_secs(20);
/// A file never runs as a page of this server, whatever its bytes.
const FILE: [(HeaderName, &str); 3] = [
    (header::CACHE_CONTROL, "no-store"),
    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    (
        header::CONTENT_SECURITY_POLICY,
        "default-src 'none'; sandbox",
    ),
];

type Answer = Result<Response, Refusal>;

/// The first value of a key in the query. An empty one is none.
fn param(parts: &Parts, wanted: &str) -> Option<String> {
    let query = parts.uri.query().unwrap_or_default();
    let mut pairs = url::form_urlencoded::parse(query.as_bytes());
    let (_, value) = pairs.find(|(key, _)| key == wanted)?;
    (!value.is_empty()).then(|| value.into_owned())
}

fn flag(parts: &Parts, name: &str) -> bool {
    param(parts, name).as_deref() == Some("1")
}

/// One cookie for each share, so a guest keeps every link they joined, and a
/// page of one never acts with the session of another.
fn cookie_name(share_id: &str) -> String {
    format!("t3_guest_{share_id}")
}

/// The session for the share that the query names. Without one it is empty,
/// which no share takes.
fn session(parts: &Parts) -> String {
    let find = || {
        let name = cookie_name(&param(parts, "share")?);
        let cookies = parts.headers.get_all(header::COOKIE);
        let cookies = { cookies.iter() }.filter_map(|cookies| cookies.to_str().ok());
        let mut cookies = cookies.flat_map(|cookies| cookies.split(';'));
        cookies.find_map(|cookie| {
            let (key, value) = cookie.trim().split_once('=')?;
            (key == name).then(|| value.trim_matches('"').to_owned())
        })
    };
    find().unwrap_or_default()
}

fn no_content() -> Response {
    let headers = [(header::CACHE_CONTROL, "no-store")];
    (StatusCode::NO_CONTENT, headers).into_response()
}

fn json(value: Value) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
}

async fn redeem(shares: Arc<Shares>, request: Request) -> Answer {
    let (parts, body) = request.into_parts();
    // Whoever sends it is a stranger until the invite in it was good.
    let asked = read_redeem(&parts.headers, body).await?;
    let share_id = shares.invited(&asked.credential).await;
    let share_id = share_id.ok_or(Refusal::Invalid)?;
    let joining = Arc::clone(&shares);
    let joining = async move { joining.redeem(asked).await };
    let ((share_id, token), place) = shares.in_turn(&share_id, joining).await?;
    BodyDeadline::vouch_for_guest(&parts.extensions, shares.pass(token.clone(), place));
    let cookie = format!(
        "{}={token}; Max-Age={}; Path={PREFIX}; HttpOnly; Secure; SameSite=Strict",
        cookie_name(share_id.as_str()),
        SHARE_TTL.as_secs(),
    );
    let cookie = HeaderValue::try_from(cookie).map_err(|_| Refusal::Rejected)?;
    let mut response = no_content();
    response.headers_mut().insert(header::SET_COOKIE, cookie);
    Ok(response)
}

/// Lets a guest who comes back skip the question for their name.
async fn joined(shares: Arc<Shares>, parts: Parts) -> Answer {
    shares.check(&session(&parts)).await?;
    Ok(no_content())
}

async fn submit(shares: Arc<Shares>, request: Request) -> Answer {
    let (parts, body) = request.into_parts();
    // Before the body is read, so only a guest can make this server take 10 MB.
    let session = session(&parts);
    let share_id = shares.share_of(&session).await.ok_or(Refusal::Invalid)?;
    let admission = {
        let (shares, session) = (Arc::clone(&shares), session.clone());
        let headers = parts.headers.clone();
        async move { shares.admit_message(&session, &headers).await }
    };
    let (message, place) = shares.in_turn(&share_id, admission).await?;
    let pass = shares.pass(session.clone(), place);
    let ended = pass.ended.clone();
    BodyDeadline::vouch_for_guest(&parts.extensions, pass);
    let submission = tokio::select! {
        submission = read_submission(&parts.headers, body) => submission?,
        // Nobody would take what still comes.
        () = ended.cancelled() => return Err(Refusal::Inactive),
    };
    if param(&parts, "share").as_deref() != Some(&submission.share_id) {
        return Err(Refusal::BadRequest);
    }
    // On its own: a guest who hangs up now would leave files behind that no
    // message names.
    let submitted = tokio::spawn(async move {
        let _message = message;
        shares.submit(&session, submission).await
    });
    submitted.await.map_err(|_| Refusal::Rejected)??;
    Ok(no_content())
}

/// Server-sent events with a heartbeat, never cached or held back on the way
/// (`eventStreamResponse`).
fn event_stream(events: Events, clock: Arc<dyn Clock>) -> Response {
    let lines = events.filter_map(async |event| match talia_json::to_string(&event) {
        Ok(json) => Some(Bytes::from(format!("data: {json}\n\n"))),
        Err(error) => {
            // The reader misses one event instead of all that follow.
            tracing::warn!(%error, "dropped a stream event that could not be written");
            None
        }
    });
    let body = Body::from_stream(with_heartbeat(lines, clock).map(Ok::<_, Infallible>));
    let headers = [
        (header::CONTENT_TYPE, "text/event-stream"),
        // `no-transform` keeps what compresses on the way from holding it back.
        (header::CACHE_CONTROL, "no-store, no-transform"),
        (HeaderName::from_static("x-accel-buffering"), "no"),
    ];
    (headers, body).into_response()
}

fn with_heartbeat(
    lines: impl Stream<Item = Bytes> + Send + 'static,
    clock: Arc<dyn Clock>,
) -> impl Stream<Item = Bytes> + Send + 'static {
    // One at the start, then one each interval, whatever else goes out.
    let first = clock.sleep(Duration::ZERO);
    stream::unfold(
        (Box::pin(lines), first, clock),
        |(mut lines, mut beat, clock)| async move {
            tokio::select! {
                biased;
                line = lines.next() => Some((line?, (lines, beat, clock))),
                () = &mut beat => {
                    let next = clock.sleep(HEARTBEAT);
                    Some((Bytes::from_static(b": ping\n\n"), (lines, next, clock)))
                }
            }
        },
    )
}

async fn stream_thread(shares: Arc<Shares>, parts: Parts) -> Answer {
    let options = SharedOptions {
        compact_turn_items: flag(&parts, "compactTurnItems"),
        dedupe_bodies: flag(&parts, "dedupeBodies"),
        compact_ids: flag(&parts, "compactIds"),
        text_deltas: flag(&parts, "textDeltas"),
        compact_item_bodies: flag(&parts, "compactItemBodies"),
        prune_off_window_messages: flag(&parts, "pruneOffWindowMessages"),
    };
    let clock = shares.env.get().clock.clone();
    let events = shares.stream(&session(&parts), options).await?;
    Ok(event_stream(events, clock))
}

fn asked_item(parts: &Parts) -> Result<String, Refusal> {
    param(parts, "item").ok_or(Refusal::BadRequest)
}

async fn item(shares: Arc<Shares>, parts: Parts) -> Answer {
    let item = asked_item(&parts)?;
    Ok(json(shares.item(&session(&parts), &item).await?))
}

async fn history(shares: Arc<Shares>, parts: Parts) -> Answer {
    let cursor = param(&parts, "cursor").ok_or(Refusal::BadRequest)?;
    let (ids, bodies) = (
        flag(&parts, "compactIds"),
        flag(&parts, "compactItemBodies"),
    );
    let session = session(&parts);
    let page = shares.history(&session, &cursor, ids, bodies);
    Ok(json(page.await?))
}

/// Ends when the command settles. The page closes its `EventSource` on that
/// last frame, so the browser does not come back.
async fn command_output(shares: Arc<Shares>, parts: Parts) -> Answer {
    let item = asked_item(&parts)?;
    let clock = shares.env.get().clock.clone();
    let frames = shares.command_output(session(&parts), &item).await?;
    Ok(event_stream(frames, clock))
}

/// `htmlRenderFileName`
fn page_name(title: &str) -> String {
    let mut name = String::new();
    for c in title.chars() {
        let breaks = c.is_control() || r#"\/:*?"<>|"#.contains(c);
        match breaks || talia_prims::js::is_js_whitespace(c) {
            true if name.ends_with(' ') => {}
            true => name.push(' '),
            false => name.push(c),
        }
    }
    let cut = slice(trim(&name), 0, Some(120)).into_owned();
    let cut = cut.trim_end_matches(|c| talia_json::utf16::lone_surrogate(c).is_some());
    match trim(cut) {
        "" => "Page.html".to_owned(),
        name => format!("{name}.html"),
    }
}

async fn render(shares: Arc<Shares>, parts: Parts) -> Answer {
    let item = asked_item(&parts)?;
    let (path, title) = shares.render(&session(&parts), &item).await?;
    let name = page_name(&title);
    let mut response = guests::html_page(path, &name, &parts.method, &parts.headers).await;
    // Each load asks for the share again, so an ended link stops it at once.
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

async fn send_file(
    path: std::path::PathBuf,
    more: &[(HeaderName, &str)],
    method: &Method,
) -> Response {
    let headers: Vec<_> = FILE.iter().chain(more).cloned().collect();
    match guests::file(path, &headers, method).await {
        Ok(response) => response,
        Err(error) => {
            tracing::warn!(%error, "a file for a guest could not be read");
            let headers = [(header::CACHE_CONTROL, "no-store")];
            (StatusCode::INTERNAL_SERVER_ERROR, headers).into_response()
        }
    }
}

/// Pictures of the four checked types load in the page. Everything else is a
/// download, so a page or drawing of a guest never opens on this address.
async fn attachment(shares: Arc<Shares>, parts: Parts) -> Answer {
    let id = param(&parts, "id").ok_or(Refusal::BadRequest)?;
    let (path, attachment) = shares.attachment(&session(&parts), &id).await?;
    let picture = match &attachment {
        ChatAttachment::ChatImageAttachment(image) => Some(image.mime_type.as_str()),
        _ => None,
    };
    let picture = picture.filter(|kind| {
        matches!(
            *kind,
            "image/png" | "image/jpeg" | "image/gif" | "image/webp"
        )
    });
    let name = match &attachment {
        ChatAttachment::ChatImageAttachment(file) => file.name.as_str(),
        ChatAttachment::ChatFileAttachment(file) => file.name.as_str(),
        ChatAttachment::ChatUnknownAttachment(file) => file.name.as_str(),
    };
    let download = guests::content_disposition(name);
    let headers = match picture {
        Some(kind) => vec![(header::CONTENT_TYPE, kind)],
        None => vec![
            (header::CONTENT_TYPE, "application/octet-stream"),
            (header::CONTENT_DISPOSITION, download.as_str()),
        ],
    };
    Ok(send_file(path, &headers, &parts.method).await)
}

/// Only a picture that a reply shows loads.
async fn media(shares: Arc<Shares>, parts: Parts) -> Answer {
    let path = param(&parts, "path").ok_or(Refusal::BadRequest)?;
    let (path, kind) = shares.media(&session(&parts), path).await?;
    Ok(send_file(path, &[(header::CONTENT_TYPE, kind)], &parts.method).await)
}

/// Every route that reads takes the cookie, so an answer lets in who asked, as
/// a guest: a stream, too, is on a connection that is no stranger's.
fn reads<F>(shares: &Arc<Shares>, answer: fn(Arc<Shares>, Parts) -> F) -> MethodRouter
where
    F: Future<Output = Answer> + Send + 'static,
{
    let shares = Arc::clone(shares);
    get(move |request: Request| {
        let shares = Arc::clone(&shares);
        let parts = request.into_parts().0;
        async move {
            let session = session(&parts);
            let extensions = parts.extensions.clone();
            let answer = answer(Arc::clone(&shares), parts);
            let Some(share_id) = shares.share_of(&session).await else {
                // Refused by what it asks, before anything is read.
                return answer.await;
            };
            let (answer, place) = shares.in_turn(&share_id, answer).await?;
            BodyDeadline::vouch_for_guest(&extensions, shares.pass(session, place));
            Ok(answer)
        }
    })
}

fn takes<F>(shares: &Arc<Shares>, answer: fn(Arc<Shares>, Request) -> F) -> MethodRouter
where
    F: Future<Output = Answer> + Send + 'static,
{
    let shares = Arc::clone(shares);
    post(move |request: Request| answer(Arc::clone(&shares), request))
}

pub(crate) fn register(app: &mut Registry, shares: &Arc<Shares>) {
    for (path, route) in [
        ("session", reads(shares, joined)),
        ("stream", reads(shares, stream_thread)),
        ("render", reads(shares, render)),
        ("item", reads(shares, item)),
        ("history", reads(shares, history)),
        ("command-output", reads(shares, command_output)),
        ("attachment", reads(shares, attachment)),
        ("media", reads(shares, media)),
    ] {
        app.http(Method::GET, &format!("{PREFIX}/{path}"), route);
    }
    for (path, route) in [
        ("redeem", takes(shares, redeem)),
        ("messages", takes(shares, submit)),
    ] {
        app.http(Method::POST, &format!("{PREFIX}/{path}"), route);
    }
}

#[cfg(test)]
mod tests;
