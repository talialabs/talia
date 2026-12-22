//! The file a tab downloaded, fetched by the person (`serveDownload` of
//! `preview/ServerBrowserStream.ts`).
//!
//! This gives access to a file, so all of it is here: a session that may read
//! gets only what a tab holds in memory, found by its id. No path comes from
//! the request.

use std::path::Path;

use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use rustix::fs::OFlags;
use talia_auth::TicketUse;
use tokio::io::AsyncReadExt as _;

use super::{may_not_read, not_found, query};
use crate::feature::Services;

const CHUNK: usize = 64 * 1024;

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
