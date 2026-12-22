//! The files that pass between a tab and the person: what it downloaded, and
//! what they give its file picker (`serveDownload` and `receiveUpload` of
//! `preview/ServerBrowserStream.ts`).
//!
//! These give access to files, so all of it is here. A session that may read
//! gets only what a tab holds in memory, found by its id: no path comes from
//! the request. A session that may operate answers only the picker offered to
//! the viewer who holds the tab, by the id of that offer, and what it sends
//! never reaches the server's disk.

use std::path::Path;

use axum::body::{Body, Bytes};
use axum::extract::multipart::MultipartError;
use axum::extract::{DefaultBodyLimit, FromRequest as _, Multipart, Request};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use rustix::fs::OFlags;
use talia_auth::TicketUse;
use tokio::io::AsyncReadExt as _;

use super::{may_not_read, not_found, query};
use crate::browser::Sent;
use crate::feature::Services;
use crate::open_route::may_not_operate;

const CHUNK: usize = 64 * 1024;
/// Upstream's limits for one upload.
const MOST_FILES: usize = 20;
const MOST_UPLOADED: usize = 100 * 1024 * 1024;
/// Room for the boundaries and headers of that many parts.
const FRAMING: usize = 1024 * 1024;

/// A regular file and its size now: the agent knows its path, and may have
/// changed it. A link in its place is not followed.
async fn open(path: &Path) -> Option<(tokio::fs::File, u64)> {
    // Without waiting for a writer, should a pipe be there.
    let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let file = tokio::fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits().cast_signed())
        .open(path)
        .await
        .ok()?;
    let found = file.metadata().await.ok()?;
    found.is_file().then_some((file, found.len()))
}

/// The file, a piece at a time.
fn pieces(file: tokio::io::Take<tokio::fs::File>) -> Body {
    Body::from_stream(futures_util::stream::try_unfold(
        file,
        |mut file| async move {
            let mut piece = vec![0; CHUNK];
            let read = file.read(&mut piece).await?;
            piece.truncate(read);
            Ok::<_, std::io::Error>((read > 0).then(|| (Bytes::from(piece), file)))
        },
    ))
}

pub(crate) async fn download(services: &Services, request: Request) -> Response {
    let (parts, _) = request.into_parts();
    let session = match services
        .auth
        .authenticate_upgrade(&parts, TicketUse::Media)
        .await
    {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    if !session.has_scope("orchestration:read") {
        return may_not_read(&services.uuids.v4().replace('-', ""));
    }
    let query = query(&parts);
    let value = |name: &str| query.get(name).map_or("", String::as_str);
    let saved = services
        .browser
        .existing(value("threadId"), value("tabId"))
        .and_then(|tab| tab.kept.find(value("id")));
    let Some(saved) = saved else {
        return not_found();
    };
    let Some((file, length)) = open(&saved.path).await else {
        return not_found();
    };
    let disposition = talia_web::content_disposition(Some(&saved.file_name));
    (
        StatusCode::OK,
        [
            (header::CACHE_CONTROL, "private, max-age=3600".to_owned()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
            (header::CONTENT_DISPOSITION, disposition),
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; sandbox".to_owned(),
            ),
            (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
            (header::CONTENT_LENGTH, length.to_string()),
        ],
        // No more than was said, should the file grow meanwhile.
        pieces(file.take(length)),
    )
        .into_response()
}

/// The files of a `multipart/form-data` body, within upstream's limits.
async fn files(request: Request) -> Result<Vec<Sent>, Response> {
    let refused = |status: StatusCode| status.into_response();
    let mut form = Multipart::from_request(request, &())
        .await
        .map_err(|_| refused(StatusCode::BAD_REQUEST))?;
    let (mut files, mut parts, mut bytes) = (Vec::new(), 0, 0);
    let unreadable = |error: MultipartError| refused(error.status());
    while let Some(mut field) = form.next_field().await.map_err(unreadable)? {
        parts += 1;
        if parts > MOST_FILES {
            return Err(refused(StatusCode::PAYLOAD_TOO_LARGE));
        }
        let name = field.file_name().map(str::to_owned);
        let mime_type = field.content_type().unwrap_or_default().to_owned();
        let mut content = Vec::new();
        while let Some(chunk) = field.chunk().await.map_err(unreadable)? {
            bytes += chunk.len();
            if bytes > MOST_UPLOADED {
                return Err(refused(StatusCode::PAYLOAD_TOO_LARGE));
            }
            content.extend_from_slice(&chunk);
        }
        // A field that is no file says nothing to the page.
        if let Some(name) = name {
            files.push(Sent {
                name,
                mime_type,
                bytes: content,
            });
        }
    }
    Ok(files)
}

pub(crate) async fn upload(services: &Services, mut request: Request) -> Response {
    // The files are counted as they are read; this bounds what is around them.
    DefaultBodyLimit::max(MOST_UPLOADED + FRAMING).apply(&mut request);
    let (parts, body) = request.into_parts();
    let session = match services
        .auth
        .authenticate_upgrade(&parts, TicketUse::Media)
        .await
    {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    if !session.has_scope("preview:operate") {
        return may_not_operate(&services.uuids.v4().replace('-', ""));
    }
    let query = query(&parts);
    let value = |name: &str| query.get(name).map_or("", String::as_str);
    let gone = || {
        let said = "The page's file picker is no longer open.";
        (StatusCode::CONFLICT, said).into_response()
    };
    // Looked at before the files are taken in, and again when they are given.
    let tab = services.browser.existing(value("threadId"), value("tabId"));
    let Some(tab) = tab else {
        return gone();
    };
    let Some(_reading) = tab.read_answer(value("chooser")) else {
        return gone();
    };
    let files = match files(Request::from_parts(parts.clone(), body)).await {
        Ok(files) => files,
        Err(refusal) => return refusal,
    };
    if tab.answer_chooser(value("chooser"), files).await {
        StatusCode::NO_CONTENT.into_response()
    } else {
        gone()
    }
}
