//! `GET /api/assets/<token>/<name>` (`http.ts:117-466`, `842-923`): the types,
//! sandbox headers, validators and ranges of a signed file.

use std::fs::{File, Metadata};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use axum::body::Bytes;
use axum::http::{HeaderMap, HeaderName, Method, StatusCode, header};
use rustix::fs::OFlags;
use sha2::{Digest as _, Sha256};
use talia_kernel::FaviconSource;
use tokio::io::AsyncReadExt as _;
use tokio::sync::Semaphore;

use crate::Web;
use crate::assets::{self, Claims, Signed, content_disposition};
use crate::copies;
use crate::host_media;
use crate::mcp_app;
use crate::mime;
use crate::reply::{Body, Reply};
use crate::shrink::Fit;
use crate::static_files::{http_date, matches_etag, weak_etag};
use crate::store;

/// The image of an `.icns` that is served: the smallest this wide.
const ICNS_MIN_SIZE: u32 = 96;
const HTML_TYPE: &str = "text/html; charset=utf-8";
/// Opaque origin blocks cookies, storage and API access while allowing
/// scripts. No modals: a page an agent made can open without a click.
const HTML_POLICY: &str = "sandbox allow-scripts allow-forms allow-popups allow-downloads";
const SVG_POLICY: &str = "default-src 'none'; style-src 'unsafe-inline'; sandbox";
const DOWNLOAD_POLICY: &str = "default-src 'none'; sandbox";
/// `MCP_APP_MAX_HTML_BYTES`: what is hashed or amended in memory.
const MAX_HASHED: u64 = 5 * 1024 * 1024;
/// A page a little larger still gets the scroll script.
const MAX_PAGE: u64 = MAX_HASHED + 128 * 1024;
/// A page larger than this goes out without the script that leaves fullscreen.
const MAX_ESCAPED: u64 = 32 * 1024 * 1024;

/// talia's own, on a video or sound of the machine: which state of the file the bytes are of. Upstream
/// says none there. The native app keeps parts only where each says this.
const REVISION: &str = "x-talia-file-revision";

/// Files that are read whole at a time, before [`crate::packed`] counts them.
static READING: Semaphore = Semaphore::const_new(2);

/// `FILE_PREVIEW_SCROLL_SCRIPT` and `HTML_RENDER_ESCAPE_SCRIPT`, checked
/// against upstream's by `upstream_cases`.
pub(crate) const SCROLL_SCRIPT: &str = include_str!("scripts/file-preview-scroll.html");
pub(crate) const ESCAPE_SCRIPT: &str = include_str!("scripts/html-render-escape.html");

/// A file that a signed URL turned out to name.
struct Asset {
    path: PathBuf,
    /// Read from this instead of the path.
    file: Option<File>,
    /// The type the claims name.
    mime_type: Option<String>,
    download: bool,
    file_name: Option<String>,
    /// `renderIntent: "file-preview"`.
    preview: bool,
    /// `renderIntent: "mcp-app"`, with the proof its frame is given.
    app: Option<Option<String>>,
}

impl Asset {
    fn plain(path: PathBuf) -> Self {
        Self {
            path,
            file: None,
            mime_type: None,
            download: false,
            file_name: None,
            preview: false,
            app: None,
        }
    }
}

fn token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"_!#$&^.+-".contains(&b)
}

/// `^[\w!#$&^.+-]+/[\w!#$&^.+-]+$`.
pub(crate) fn plain_mime(mime_type: &str) -> bool {
    mime_type.split_once('/').is_some_and(|(kind, sub)| {
        !kind.is_empty()
            && !sub.is_empty()
            && kind.bytes().all(token_char)
            && sub.bytes().all(token_char)
    })
}

/// Types that render as XML documents.
fn xml_document(mime_type: &str) -> bool {
    let lower = mime_type.to_ascii_lowercase();
    lower.ends_with("/xml") || lower.contains("/xml-") || lower.ends_with("+xml")
}

/// `assetResponseHeaders`. The served type and its sandbox come from one
/// answer, so they cannot disagree. Returns the type.
fn asset_headers(reply: &mut Reply, asset: &Asset) -> String {
    reply.set(header::CACHE_CONTROL, "private, max-age=3600");
    reply.set(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    let claimed = asset.mime_type.as_deref();
    if asset.download {
        let safe = claimed.filter(|m| {
            plain_mime(m) && !m.trim().eq_ignore_ascii_case("text/html") && !xml_document(m.trim())
        });
        reply.set(
            header::CONTENT_DISPOSITION,
            &content_disposition(asset.file_name.as_deref()),
        );
        reply.set(header::CONTENT_SECURITY_POLICY, DOWNLOAD_POLICY);
        let served = safe.unwrap_or("application/octet-stream").to_owned();
        reply.set(header::CONTENT_TYPE, &served);
        return served;
    }
    let claimed = claimed
        .map(|m| talia_prims::js::trim(m.split(';').next().unwrap_or_default()).to_lowercase())
        .filter(|m| plain_mime(m));
    let path = asset.path.to_string_lossy();
    let served = claimed
        .or_else(|| mime::preview(&path).map(str::to_owned))
        .or_else(|| mime::standard(&path).map(str::to_owned))
        .unwrap_or_else(|| "application/octet-stream".to_owned());
    if served == "text/html" {
        reply.set(header::CONTENT_TYPE, HTML_TYPE);
        reply.set(header::CONTENT_SECURITY_POLICY, HTML_POLICY);
        return HTML_TYPE.to_owned();
    }
    reply.set(header::CONTENT_TYPE, &served);
    if xml_document(&served) {
        reply.set(header::CONTENT_SECURITY_POLICY, SVG_POLICY);
    }
    served
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Range {
    Unsatisfiable,
    Part { start: u64, end: u64 },
}

/// `assetByteRange`: one range of bytes, anything else is ignored.
pub(crate) fn byte_range(header: &str, size: u64) -> Option<Range> {
    let header = header.trim();
    let spec = header
        .get(..6)
        .filter(|unit| unit.eq_ignore_ascii_case("bytes="))
        .map(|_| &header[6..])?;
    let (first, last) = spec.split_once('-')?;
    let number = |text: &str| -> Option<Option<u64>> {
        if !text.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some((!text.is_empty()).then(|| text.parse().unwrap_or(u64::MAX)))
    };
    let (first, last) = (number(first)?, number(last)?);
    if first.is_none() && last.is_none() || first.zip(last).is_some_and(|(f, l)| l < f) {
        return None;
    }
    if size == 0 || first.is_some_and(|f| f >= size) || (first.is_none() && last == Some(0)) {
        return Some(Range::Unsatisfiable);
    }
    let start = first.unwrap_or_else(|| size.saturating_sub(last.unwrap_or(0)));
    let end = match (first, last) {
        (Some(_), Some(last)) if last < size => last,
        _ => size - 1,
    };
    Some(Range::Part { start, end })
}

fn value(request: &HeaderMap, name: HeaderName) -> Option<&str> {
    request.get(name).and_then(|v| v.to_str().ok())
}

/// A 304 for a validator the client already has.
fn unchanged(mut reply: Reply) -> Reply {
    reply.status = StatusCode::NOT_MODIFIED;
    reply.set(header::VARY, "Accept-Encoding");
    reply
}

/// Narrows an answer to the asked part. `None` means the whole file goes out.
fn apply_range(reply: &mut Reply, range: &str, size: u64) -> Option<(u64, u64)> {
    match byte_range(range, size)? {
        Range::Unsatisfiable => {
            reply.status = StatusCode::RANGE_NOT_SATISFIABLE;
            reply.set(header::CONTENT_RANGE, &format!("bytes */{size}"));
            Some((0, 0))
        }
        Range::Part { start, end } => {
            reply.status = StatusCode::PARTIAL_CONTENT;
            reply.set(
                header::CONTENT_RANGE,
                &format!("bytes {start}-{end}/{size}"),
            );
            Some((start, end - start + 1))
        }
    }
}

fn hex32(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Another one as soon as the file is written or replaced, also with as many bytes in the same second:
/// what `fileRevision` of `assets.createUrl` is made of.
pub(crate) fn revision(info: &Metadata) -> String {
    let of = [
        i128::from(info.dev()),
        i128::from(info.ino()),
        i128::from(info.size()),
        i128::from(info.mtime()),
        i128::from(info.mtime_nsec()),
        i128::from(info.ctime()),
        i128::from(info.ctime_nsec()),
    ];
    hex32(format!("{of:?}").as_bytes())
}

/// `filePreviewHashedResponse`: a workspace file keeps its URL while it is
/// edited, so its validator is made of its bytes.
fn hashed(
    mut reply: Reply,
    body: Vec<u8>,
    request: &HeaderMap,
    accept_ranges: bool,
    range: Option<&str>,
) -> Reply {
    let etag = format!("W/\"fp-{}\"", hex32(&body));
    if matches_etag(value(request, header::IF_NONE_MATCH), &etag) {
        reply.set(header::ETAG, &etag);
        return unchanged(reply);
    }
    if accept_ranges {
        reply.set(header::ACCEPT_RANGES, "bytes");
    }
    let size = body.len() as u64;
    let body = Bytes::from(body);
    if let Some((start, len)) = range.and_then(|range| apply_range(&mut reply, range, size)) {
        if reply.status == StatusCode::PARTIAL_CONTENT {
            let start = usize::try_from(start).unwrap_or(usize::MAX);
            let end = start.saturating_add(usize::try_from(len).unwrap_or(usize::MAX));
            // A copy: a slice would hold all of it.
            let part = &body[start.min(body.len())..end.min(body.len())];
            reply.body = Body::Bytes(Bytes::copy_from_slice(part));
        }
        return reply;
    }
    reply.set(header::ETAG, &etag);
    reply.body = Body::Bytes(body);
    reply
}

/// The whole file, or `None` when it is larger than `limit`.
async fn read_bounded(path: &Path, limit: u64) -> std::io::Result<Option<Vec<u8>>> {
    let file = tokio::fs::File::open(path).await?;
    if file.metadata().await?.len() > limit {
        return Ok(None);
    }
    let _turn = READING.acquire().await;
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).await?;
    Ok((bytes.len() as u64 <= limit).then_some(bytes))
}

fn read_failed(error: &std::io::Error) -> Reply {
    tracing::error!(%error, "could not read a file to serve");
    Reply::text(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error")
}

/// The document of an MCP app, with what it runs on. The proof is never given
/// to anything but a frame: not to a fetch that could read it, nor to a cache.
async fn app_document(
    mut reply: Reply,
    path: &Path,
    proof: Option<&str>,
    request: &HeaderMap,
) -> Reply {
    let bytes = match read_bounded(path, mcp_app::MAX_STORED).await {
        Ok(Some(bytes)) => bytes,
        Ok(None) => {
            let message = "MCP app is too large to preview.";
            return Reply::text(StatusCode::PAYLOAD_TOO_LARGE, message);
        }
        Err(error) => return read_failed(&error),
    };
    // As upstream decodes the file: one byte order mark is not text.
    let text = String::from_utf8_lossy(&bytes);
    let html = mcp_app::page(text.strip_prefix('\u{feff}').unwrap_or(&text));
    if proof.is_some() {
        reply.set(header::CACHE_CONTROL, "private, no-store");
    }
    reply.set(header::REFERRER_POLICY, "no-referrer");
    let says = |name: &str, otherwise: &'static str| {
        let value = request.get(name).and_then(|value| value.to_str().ok());
        value.unwrap_or(otherwise).to_owned()
    };
    let framed = says("sec-fetch-mode", "navigate") == "navigate"
        && says("sec-fetch-dest", "iframe") == "iframe";
    let html = match proof.is_none() || framed {
        true => mcp_app::framed(&html, proof),
        false => html,
    };
    reply.body = Body::Bytes(html.into_bytes().into());
    reply
}

/// `assetFileResponse`.
async fn file_response(asset: Asset, method: &Method, request: &HeaderMap, escape: bool) -> Reply {
    let mut reply = Reply::empty(StatusCode::OK);
    let served = asset_headers(&mut reply, &asset);
    if asset.preview {
        // The URL stays while the file changes, so a reload must ask.
        reply.set(header::CACHE_CONTROL, "private, no-cache");
    }
    let page = !asset.download && served == HTML_TYPE;
    if let Some(proof) = &asset.app
        && page
    {
        return app_document(reply, &asset.path, proof.as_deref(), request).await;
    }
    let preview_page = asset.preview && page;
    if preview_page {
        match read_bounded(&asset.path, MAX_PAGE).await {
            Ok(Some(mut body)) => {
                body.extend_from_slice(SCROLL_SCRIPT.as_bytes());
                return hashed(reply, body, request, false, None);
            }
            // Too large to hold: as it is.
            Ok(None) => {}
            Err(error) => return read_failed(&error),
        }
    }
    if escape && page {
        if method == Method::HEAD {
            return reply;
        }
        match read_bounded(&asset.path, MAX_ESCAPED).await {
            Ok(Some(mut body)) => {
                body.extend_from_slice(ESCAPE_SCRIPT.as_bytes());
                reply.body = Body::Bytes(body.into());
                return reply;
            }
            Ok(None) => {}
            Err(error) => return read_failed(&error),
        }
    }
    let audible = |m: &str| {
        let lower = m.to_ascii_lowercase();
        lower.starts_with("audio/") || lower.starts_with("video/")
    };
    let media = asset.mime_type.as_deref().is_some_and(audible);
    if media {
        // A file without an identity cannot promise the same bytes twice.
        reply.set(header::CACHE_CONTROL, "private, no-store");
    }
    let range = value(request, header::RANGE)
        .filter(|range| !range.is_empty())
        .filter(|_| method == Method::GET && !request.contains_key(header::IF_RANGE));
    if asset.preview
        && !preview_page
        && asset.file.is_none()
        && !media
        && !audible(&served)
        && (range.is_none() || request.contains_key(header::IF_NONE_MATCH))
    {
        match read_bounded(&asset.path, MAX_HASHED).await {
            Ok(Some(body)) => return hashed(reply, body, request, true, range),
            Ok(None) => {}
            Err(error) => return read_failed(&error),
        }
    }
    let info = match &asset.file {
        Some(file) => file.metadata(),
        None => tokio::fs::metadata(&asset.path).await,
    };
    let Ok(info) = info else {
        return Reply::not_found();
    };
    if !info.is_file() {
        return Reply::not_found();
    }
    let size = info.len();
    if media && asset.file.is_some() {
        reply.set(HeaderName::from_static(REVISION), &revision(&info));
    }
    if !media && !asset.preview {
        let modified = info.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let etag = weak_etag(size, modified);
        reply.set(header::LAST_MODIFIED, &http_date(modified));
        reply.set(header::ETAG, &etag);
        // Dates have whole seconds, so only the entity tag revalidates.
        if matches_etag(value(request, header::IF_NONE_MATCH), &etag) {
            return unchanged(reply);
        }
    }
    reply.set(header::ACCEPT_RANGES, "bytes");
    let (mut offset, mut len) = (0, size);
    if let Some(part) = range.and_then(|range| apply_range(&mut reply, range, size)) {
        if reply.status == StatusCode::RANGE_NOT_SATISFIABLE {
            return reply;
        }
        (offset, len) = part;
    }
    reply.body = match asset.file {
        _ if len == 0 => Body::Bytes(Bytes::new()),
        Some(file) => Body::Open { file, offset, len },
        None => Body::File {
            path: asset.path,
            offset,
            len,
        },
    };
    reply
}

/// A page an agent made, sandboxed as behind a signed URL.
pub(crate) async fn html_page(
    path: PathBuf,
    name: &str,
    method: &Method,
    request: &HeaderMap,
) -> Reply {
    let mut asset = Asset::plain(path);
    asset.mime_type = Some("text/html".to_owned());
    asset.file_name = Some(name.to_owned());
    file_response(asset, method, request, false).await
}

/// A whole file with headers of the caller (`HttpServerResponse.file`).
pub(crate) async fn plain_file(path: PathBuf) -> std::io::Result<Reply> {
    let info = tokio::fs::metadata(&path).await?;
    let (len, modified) = (info.len(), info.modified()?);
    let mut reply = Reply::empty(StatusCode::OK);
    reply.set(header::ETAG, &weak_etag(len, modified));
    reply.set(header::LAST_MODIFIED, &http_date(modified));
    reply.body = Body::File {
        path,
        offset: 0,
        len,
    };
    Ok(reply)
}

/// Bytes made for this answer, as an image of a tool or of an icon.
fn bytes_response(bytes: Vec<u8>, mime_type: &str, request: &HeaderMap) -> Reply {
    let etag = format!("W/\"b-{}\"", hex32(&bytes));
    let mut reply = Reply::empty(StatusCode::OK);
    reply.set(header::CACHE_CONTROL, "private, max-age=3600");
    reply.set(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    reply.set(header::ETAG, &etag);
    if matches_etag(value(request, header::IF_NONE_MATCH), &etag) {
        return unchanged(reply);
    }
    reply.set(header::CONTENT_TYPE, mime_type);
    reply.body = Body::Bytes(bytes.into());
    reply
}

/// The image inside an `.icns` icon.
async fn serve_icns(path: &Path, request: &HeaderMap) -> Reply {
    let Ok(bytes) = tokio::fs::read(path).await else {
        return Reply::not_found();
    };
    match crate::images::icns_png(&bytes, ICNS_MIN_SIZE) {
        Some(png) => bytes_response(png.to_vec(), "image/png", request),
        None => Reply::not_found(),
    }
}

fn attachment(path: PathBuf, claims: Claims) -> Asset {
    Asset {
        path,
        file: None,
        mime_type: claims.mime_type,
        download: claims.download == Some(true),
        file_name: claims.file_name,
        preview: false,
        app: claims.render_intent.map(|_| None),
    }
}

/// `suffix` is the path below the route, as the URL parser leaves it, and
/// `escape` whether the query asks for the fullscreen script. The name of an
/// attachment or an icon is not checked.
pub(crate) async fn serve(
    web: &Web,
    suffix: &str,
    escape: bool,
    method: &Method,
    request: &HeaderMap,
) -> Reply {
    let Some((token, name)) = suffix
        .split_once('/')
        .filter(|(token, _)| !token.is_empty())
    else {
        return Reply::not_found();
    };
    let Some((signed, fit)) = assets::signed(web, token).await else {
        return Reply::not_found();
    };
    let asset = match signed {
        Signed::Attachment(claims) => {
            let attachments = web.attachments_dir();
            let Some(path) = store::path_by_id(&attachments, &claims.attachment_id).await else {
                return Reply::not_found();
            };
            let proven = claims.mcp_app_document_id.is_some();
            let mut asset = attachment(path, claims);
            if proven {
                match assets::document_proof(web, token).await {
                    Ok(proof) => asset.app = Some(Some(proof)),
                    Err(error) => return read_failed(&error),
                }
            }
            asset
        }
        Signed::Favicon(source) => match favicon(web, &source).await {
            Some(path) if path.to_string_lossy().to_lowercase().ends_with(".icns") => {
                return serve_icns(&path, request).await;
            }
            // Served as a plain file: nothing claims a type or a download.
            Some(path) => Asset::plain(path),
            None => return Reply::not_found(),
        },
        Signed::File(source) => {
            let found = match web.files.get() {
                Some(files) => files.open(&source, name).await,
                None => None,
            };
            let Some(found) = found else {
                return Reply::not_found();
            };
            let file_name = found.download.then(|| {
                found
                    .path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default()
            });
            Asset {
                path: found.path,
                file: found.file,
                mime_type: found.mime_type.map(str::to_owned),
                download: found.download,
                file_name,
                preview: found.preview,
                app: None,
            }
        }
        Signed::ThemeBackground(theme_id) => {
            let folder = web.options.get().state_dir.join("themes");
            let found = tokio::task::spawn_blocking(move || {
                talia_themes::background_image(&folder, &theme_id)
            });
            let Ok(Some((path, file))) = found.await else {
                return Reply::not_found();
            };
            Asset {
                file: Some(file),
                ..Asset::plain(path)
            }
        }
        Signed::AppIcon(app) => match web.app_icons().file(&app).await {
            Some(path) => Asset::plain(path),
            None => return Reply::not_found(),
        },
        Signed::ToolImage(wanted) => {
            return match assets::tool_image(web, &wanted).await {
                Ok(Some((mime_type, bytes))) => bytes_response(bytes, &mime_type, request),
                _ => Reply::not_found(),
            };
        }
        Signed::HostMedia(wanted) => {
            let host = web.host_media.get();
            let clock = web.env.get().clock.clone();
            let host = host.map(|host| &**host);
            return host_media::respond(host, wanted, request, clock.as_ref()).await;
        }
    };
    if let Some(fit) = fit
        && let Some(copy) = small_copy(web, &asset, fit, method, request).await
    {
        return bytes_response(copy, "image/png", request);
    }
    file_response(asset, method, request, escape).await
}

/// The picture with as many pixels as the client has room for. By now it was looked whether the file
/// may be read, as for the whole one. `None` when that one is to be sent.
async fn small_copy(
    web: &Web,
    asset: &Asset,
    fit: Fit,
    method: &Method,
    request: &HeaderMap,
) -> Option<Vec<u8>> {
    let whole = asset.download || asset.preview || asset.app.is_some();
    if whole || method != Method::GET || request.contains_key(header::RANGE) {
        return None;
    }
    if asset_headers(&mut Reply::empty(StatusCode::OK), asset) != "image/png" {
        return None;
    }
    let file = match &asset.file {
        Some(file) => file.try_clone(),
        // A pipe that has its name would be waited for.
        None => {
            let flags = OFlags::NONBLOCK.bits().cast_signed();
            let mut options = tokio::fs::OpenOptions::new();
            let open = options.read(true).custom_flags(flags).open(&asset.path);
            match open.await {
                Ok(file) => Ok(file.into_std().await),
                Err(error) => Err(error),
            }
        }
    };
    copies::small(web, &asset.path, file.ok()?, fit).await
}

async fn favicon(web: &Web, source: &FaviconSource) -> Option<PathBuf> {
    web.favicons.get()?.file(source).await
}
