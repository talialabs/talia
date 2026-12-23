//! What the routes of guest links (`talia-guest`) take of this crate: the
//! thread's attachments and how a file goes out.

use std::path::{Path, PathBuf};

use axum::http::{HeaderMap, HeaderName, Method, header};
use axum::response::Response;
use talia_prims::UuidSource;

use crate::packed::Packer;
use crate::{serve, store};

/// The id of a new attachment of a thread (`createAttachmentId`). `file_name`
/// is that of an attachment that is no image: its id ends in its extension.
#[must_use]
pub fn new_attachment_id(
    thread_id: &str,
    file_name: Option<&str>,
    uuids: &dyn UuidSource,
) -> Option<String> {
    let segment = store::thread_segment(thread_id)?;
    let extension = file_name.map(store::file_extension);
    let suffix = store::id_suffix(extension.as_deref());
    Some(format!("{segment}-{}{suffix}", uuids.v4()))
}

/// The stored file of an attachment id that is one of this thread's.
pub async fn path_of_thread(directory: &Path, thread_id: &str, id: &str) -> Option<PathBuf> {
    let segment = store::thread_segment(thread_id)?;
    if store::parse_id(id)?.segment != segment {
        return None;
    }
    store::path_by_id(directory, id).await
}

/// `downloadContentDisposition`
#[must_use]
pub fn content_disposition(file_name: &str) -> String {
    crate::assets::content_disposition(Some(file_name))
}

/// A page an agent made. It gets an origin of its own, so its scripts can
/// neither send the reader's cookies nor call this server as the reader.
pub async fn html_page(
    path: PathBuf,
    name: &str,
    method: &Method,
    request: &HeaderMap,
) -> Response {
    let reply = serve::html_page(path, name, method, request).await;
    // Compression is the business of the layer around every route.
    reply
        .send(method, &HeaderMap::new(), &Packer::default())
        .await
}

/// A whole file with these headers.
///
/// # Errors
///
/// It cannot be read.
pub async fn file(
    path: PathBuf,
    headers: &[(HeaderName, &str)],
    method: &Method,
) -> std::io::Result<Response> {
    let mut reply = serve::plain_file(path).await?;
    reply.set(header::CONTENT_TYPE, "application/octet-stream");
    for (name, value) in headers {
        reply.set(name.clone(), value);
    }
    Ok(reply
        .send(method, &HeaderMap::new(), &Packer::default())
        .await)
}
