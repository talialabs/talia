//! Signed URLs for attachments and projects' icons, and serving them
//! (`assets/AssetAccess.ts`, `http.ts:117-466`, `842-923`). Workspace files and
//! other asset kinds are not served yet. Without somebody to look for icons,
//! every project gets the answer upstream gives one without, and the app draws
//! its initials.

use std::path::Path;

use axum::body::Bytes;
use axum::http::{HeaderMap, Method, StatusCode, header};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use talia_app::RpcError;
use talia_kernel::{Favicon, FaviconSource};
use tokio::io::AsyncReadExt as _;

use crate::Web;
use crate::images;
use crate::input::Fields;
use crate::mime;
use crate::reply::{Body, Reply};
use crate::static_files::{http_date, matches_etag, weak_etag};
use crate::store;

pub(crate) const ROUTE: &str = "/api/assets/";

const URL_TTL_MILLIS: i64 = 60 * 60_000;
/// HTML URLs are rounded up to this, so reloads hit the cache.
const HTML_BUCKET_MILLIS: i64 = 30 * 60_000;
const KIND: &str = "attachment";
const FAVICON: &str = "project-favicon";
/// An icon outside its project's folder.
const EXTERNAL_FAVICON: &str = "project-favicon-external";
/// `PROJECT_FAVICON_FALLBACK_MARKER`: the app reads it and does not ask.
const NO_FAVICON: &str = "project-favicon-missing";
/// Icon URLs last to the end of the next half hour, so reloads hit the cache.
const FAVICON_BUCKET_MILLIS: i64 = 30 * 60_000;
/// The image of an `.icns` that is served: the smallest this wide.
const ICNS_MIN_SIZE: u32 = 96;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Claims {
    version: u8,
    kind: String,
    attachment_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    download: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    file_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mime_type: Option<String>,
    expires_at: i64,
}

fn token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"_!#$&^.+-".contains(&b)
}

/// `^[\w!#$&^.+-]+/[\w!#$&^.+-]+$`.
fn plain_mime(mime_type: &str) -> bool {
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

fn inline_preview_type(extension: &str) -> Option<&'static str> {
    match extension {
        "svg" => Some("image/svg+xml"),
        "pdf" => Some("application/pdf"),
        "html" | "htm" => Some("text/html"),
        _ => mime::preview(&format!("file.{extension}")),
    }
}

/// `encodeURIComponent`, for a name in a URL path.
fn encode(name: &str) -> String {
    talia_prims::js::encode_uri_component(name).unwrap_or_default()
}

/// `downloadContentDisposition`.
pub(crate) fn content_disposition(file_name: Option<&str>) -> String {
    let Some(name) = file_name else {
        return "attachment".to_owned();
    };
    let sanitized: String = name
        .chars()
        .map(|c| {
            if c.is_control() || c == '"' || c == '\\' {
                '_'
            } else {
                c
            }
        })
        .collect();
    // Some clients decode percent escapes in the plain form.
    let chars: Vec<char> = sanitized.chars().collect();
    let fallback: String = chars
        .iter()
        .enumerate()
        .map(|(at, &c)| {
            let escape = c == '%'
                && chars
                    .get(at + 1..at + 3)
                    .is_some_and(|pair| pair.iter().all(char::is_ascii_hexdigit));
            if !(' '..='~').contains(&c) || escape {
                // One replacement for each UTF-16 unit, as JavaScript sees it
                // without the `u` flag.
                "_".repeat(c.len_utf16())
            } else {
                c.to_string()
            }
        })
        .collect();
    if fallback == sanitized {
        return format!("attachment; filename=\"{fallback}\"");
    }
    let extended = encode(&sanitized)
        .replace('\'', "%27")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('*', "%2A");
    format!("attachment; filename=\"{fallback}\"; filename*=UTF-8''{extended}")
}

fn internal(error: impl std::fmt::Display) -> RpcError {
    tracing::error!(%error, "could not issue an asset URL");
    RpcError::Die("Failed to load the asset signing key.".to_owned())
}

async fn header_of(path: &Path) -> std::io::Result<Vec<u8>> {
    let file = tokio::fs::File::open(path).await?;
    let mut bytes = Vec::new();
    file.take(images::HEADER_BYTES)
        .read_to_end(&mut bytes)
        .await?;
    Ok(bytes)
}

/// The signed claims of an icon's URL.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FaviconClaims<'a> {
    version: u8,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    workspace_root: Option<&'a str>,
    /// `null` for a project without an icon, absent for an external one.
    #[serde(skip_serializing_if = "Option::is_none")]
    relative_path: Option<Option<&'a str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_path: Option<&'a str>,
    expires_at: i64,
}

fn favicon_expiry(web: &Web) -> i64 {
    (web.env
        .get()
        .clock
        .now_millis()
        .div_euclid(FAVICON_BUCKET_MILLIS)
        + 2)
        * FAVICON_BUCKET_MILLIS
}

async fn favicon_url(web: &Web, favicon: &Favicon) -> Result<Value, RpcError> {
    let expires_at = favicon_expiry(web);
    let (kind, workspace_root, relative_path, file_path) = match &favicon.source {
        FaviconSource::Workspace { root, relative } => (
            FAVICON,
            Some(root.as_str()),
            Some(relative.as_deref()),
            None,
        ),
        FaviconSource::External { path } => (EXTERNAL_FAVICON, None, None, Some(path.as_str())),
    };
    let claims = talia_json::to_vec(&FaviconClaims {
        version: 1,
        kind,
        workspace_root,
        relative_path,
        file_path,
        expires_at,
    })
    .map_err(internal)?;
    let token = web.signer.token(&claims).await.map_err(internal)?;
    let mut result = json!({
        "relativeUrl": format!("{ROUTE}{token}/{}", encode(&favicon.name)),
        "expiresAt": expires_at,
    });
    if let Some(source_path) = &favicon.source_path {
        result["sourcePath"] = source_path.as_str().into();
    }
    Ok(result)
}

/// The answer for a `project-favicon` resource.
async fn favicon(web: &Web, payload: &Value, resource: &Fields<'_>) -> Result<Value, RpcError> {
    let found = match web.favicons.get() {
        Some(favicons) => favicons
            .locate(&payload["resource"])
            .await
            .map_err(RpcError::Fail)?,
        // Nobody looks: fetching the URL finds nothing, there as here.
        None => Favicon {
            source: FaviconSource::Workspace {
                root: resource.string("cwd")?.to_owned(),
                relative: None,
            },
            name: NO_FAVICON.to_owned(),
            source_path: None,
        },
    };
    favicon_url(web, &found).await
}

/// `assets.createUrl`.
pub(crate) async fn create_url(web: &Web, payload: &Value) -> Result<Value, RpcError> {
    let resource = Fields::of(payload)?.object("resource")?;
    let tag = resource.string("_tag")?;
    if tag == FAVICON {
        return favicon(web, payload, &resource).await;
    }
    if tag != KIND {
        return Err(RpcError::Die(format!(
            "Assets of kind {tag} are not available on this server yet"
        )));
    }
    let id = resource.name("attachmentId", 256)?;
    let Some(path) = store::path_by_id(&web.attachments_dir(), id).await else {
        return Err(RpcError::Fail(json!({
            "_tag": "AssetAttachmentNotFoundError",
            "resource": payload["resource"],
        })));
    };
    let claimed = resource.optional("mimeType")?;
    let asked_inline = resource.optional("disposition")? == Some("inline");
    let file_name = resource.optional("fileName")?;

    let extension = store::parse_id(id).and_then(|parsed| parsed.extension);
    let video = claimed
        .map(|m| talia_prims::js::trim(m.split(';').next().unwrap_or_default()))
        .filter(|m| {
            m.split_once('/').is_some_and(|(kind, sub)| {
                kind.eq_ignore_ascii_case("video") && !sub.is_empty() && sub.bytes().all(token_char)
            })
        });
    let inline = extension
        .as_deref()
        .filter(|_| asked_inline)
        .and_then(inline_preview_type);
    let dimensions = match extension {
        Some(_) => None,
        None => header_of(&path)
            .await
            .ok()
            .and_then(|bytes| images::dimensions(&bytes)),
    };
    let download = extension.is_some() && video.is_none() && inline.is_none();
    // A type the client names is kept only where it cannot make the bytes
    // render as a document.
    let mime_type = inline.or(video).or(if download { claimed } else { None });

    let mut expires_at = web.env.get().clock.now_millis() + URL_TTL_MILLIS;
    if mime_type == Some("text/html") {
        expires_at = (expires_at + HTML_BUCKET_MILLIS - 1).div_euclid(HTML_BUCKET_MILLIS)
            * HTML_BUCKET_MILLIS;
    }
    let claims = talia_json::to_vec(&Claims {
        version: 1,
        kind: KIND.to_owned(),
        attachment_id: id.to_owned(),
        download: download.then_some(true),
        file_name: file_name.map(str::to_owned),
        mime_type: mime_type.map(str::to_owned),
        expires_at,
    })
    .map_err(internal)?;
    let token = web.signer.token(&claims).await.map_err(internal)?;
    let name = match file_name {
        Some(name) => name.to_owned(),
        None => path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    };
    let mut result = json!({
        "relativeUrl": format!("{ROUTE}{token}/{}", encode(&name)),
        "expiresAt": expires_at,
    });
    if let Some((width, height)) = dimensions {
        result["imageDimensions"] = json!({ "width": width, "height": height });
    }
    Ok(result)
}

/// `assetResponseHeaders`.
fn response_headers(reply: &mut Reply, path: &str, claims: &Claims) {
    reply.set(header::CACHE_CONTROL, "private, max-age=3600");
    reply.set(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    let claimed = claims.mime_type.as_deref();
    if claims.download == Some(true) {
        let safe = claimed.filter(|m| {
            plain_mime(m) && !m.trim().eq_ignore_ascii_case("text/html") && !xml_document(m.trim())
        });
        reply.set(
            header::CONTENT_DISPOSITION,
            &content_disposition(claims.file_name.as_deref()),
        );
        reply.set(
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; sandbox",
        );
        reply.set(
            header::CONTENT_TYPE,
            safe.unwrap_or("application/octet-stream"),
        );
        return;
    }
    let mime_type = claimed
        .filter(|m| plain_mime(m))
        .or_else(|| mime::preview(path))
        .or_else(|| mime::standard(path))
        .unwrap_or("application/octet-stream");
    if mime_type == "text/html" {
        reply.set(header::CONTENT_TYPE, "text/html; charset=utf-8");
        reply.set(
            header::CONTENT_SECURITY_POLICY,
            "sandbox allow-scripts allow-forms allow-popups allow-downloads",
        );
        return;
    }
    reply.set(header::CONTENT_TYPE, mime_type);
    if xml_document(mime_type) {
        reply.set(
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; style-src 'unsafe-inline'; sandbox",
        );
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Range {
    Unsatisfiable,
    Part { start: u64, end: u64 },
}

/// `assetByteRange`: one range of bytes, anything else is ignored.
fn byte_range(header: &str, size: u64) -> Option<Range> {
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

/// What a token was signed for.
enum Signed {
    Attachment(Claims),
    Favicon(FaviconSource),
}

async fn signed(web: &Web, token: &str) -> Option<Signed> {
    let mut parts = token.split('.');
    let payload = parts.next().filter(|p| !p.is_empty())?;
    let signature = parts.next().filter(|p| !p.is_empty())?;
    let claims = web.signer.open(payload, signature).await?;
    let claims: Value = serde_json::from_slice(&claims).ok()?;
    let usable =
        claims["version"] == 1 && claims["expiresAt"].as_i64()? > web.env.get().clock.now_millis();
    if !usable {
        return None;
    }
    let text = |name: &str| claims[name].as_str().map(str::to_owned);
    match claims["kind"].as_str()? {
        KIND => serde_json::from_value(claims).ok().map(Signed::Attachment),
        FAVICON => Some(Signed::Favicon(FaviconSource::Workspace {
            root: text("workspaceRoot")?,
            relative: text("relativePath"),
        })),
        EXTERNAL_FAVICON => Some(Signed::Favicon(FaviconSource::External {
            path: text("filePath")?,
        })),
        _ => None,
    }
}

/// The PNG of an `.icns` closest to `min_size` from above, or else the largest
/// (`extractIcnsPng`).
fn icns_png(bytes: &[u8], min_size: u32) -> Option<&[u8]> {
    let number = |at: usize| {
        bytes
            .get(at..at + 4)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_be_bytes)
    };
    if number(0)? != u32::from_be_bytes(*b"icns") {
        return None;
    }
    let end = usize::try_from(number(4)?).ok()?.min(bytes.len());
    let mut best: Option<(&[u8], u32)> = None;
    let mut at = 8;
    while at + 8 <= end {
        let length = usize::try_from(number(at + 4)?).ok()?;
        if length < 8 || at + length > end {
            break;
        }
        let entry = &bytes[at + 8..at + length];
        at += length;
        if !entry.starts_with(b"\x89PNG") {
            continue;
        }
        let Some((width, _)) = images::dimensions(entry) else {
            continue;
        };
        let better = best.is_none_or(|(_, best)| {
            if best < min_size {
                width > best
            } else {
                width >= min_size && width < best
            }
        });
        if better {
            best = Some((entry, width));
        }
    }
    best.map(|(png, _)| png)
}

/// The image inside an `.icns` icon.
async fn serve_icns(path: &Path, request: &HeaderMap) -> Reply {
    let Ok(bytes) = tokio::fs::read(path).await else {
        return Reply::not_found();
    };
    let Some(png) = icns_png(&bytes, ICNS_MIN_SIZE) else {
        return Reply::not_found();
    };
    let hash: String = Sha256::digest(png)
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let etag = format!("W/\"b-{hash}\"");
    let mut reply = Reply::empty(StatusCode::OK);
    reply.set(header::CACHE_CONTROL, "private, max-age=3600");
    reply.set(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    reply.set(header::ETAG, &etag);
    let asked = request
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok());
    if matches_etag(asked, &etag) {
        reply.status = StatusCode::NOT_MODIFIED;
        reply.set(header::VARY, "Accept-Encoding");
        return reply;
    }
    reply.set(header::CONTENT_TYPE, "image/png");
    reply.body = Body::Bytes(Bytes::copy_from_slice(png));
    reply
}

/// `GET /api/assets/<token>/<name>`; the name of an attachment is not checked.
pub(crate) async fn serve(web: &Web, suffix: &str, method: &Method, request: &HeaderMap) -> Reply {
    let Some((token, _)) = suffix
        .split_once('/')
        .filter(|(token, _)| !token.is_empty())
    else {
        return Reply::not_found();
    };
    let (path, claims) = match signed(web, token).await {
        Some(Signed::Attachment(claims)) => {
            let attachments = web.attachments_dir();
            let Some(path) = store::path_by_id(&attachments, &claims.attachment_id).await else {
                return Reply::not_found();
            };
            (path, claims)
        }
        Some(Signed::Favicon(source)) => {
            let Some(favicons) = web.favicons.get() else {
                return Reply::not_found();
            };
            let Some(path) = favicons.file(&source).await else {
                return Reply::not_found();
            };
            if path.to_string_lossy().to_lowercase().ends_with(".icns") {
                return serve_icns(&path, request).await;
            }
            // Served as a plain file: nothing claims a type or a download.
            let claims = Claims {
                version: 1,
                kind: FAVICON.to_owned(),
                attachment_id: String::new(),
                download: None,
                file_name: None,
                mime_type: None,
                expires_at: 0,
            };
            (path, claims)
        }
        None => return Reply::not_found(),
    };
    let Ok(meta) = tokio::fs::metadata(&path).await else {
        return Reply::not_found();
    };
    if !meta.is_file() {
        return Reply::not_found();
    }
    let size = meta.len();

    let mut reply = Reply::empty(StatusCode::OK);
    response_headers(&mut reply, &path.to_string_lossy(), &claims);
    let media = claims.mime_type.as_deref().is_some_and(|m| {
        let lower = m.to_ascii_lowercase();
        lower.starts_with("audio/") || lower.starts_with("video/")
    });
    let value = |name| request.get(name).and_then(|v| v.to_str().ok());
    if media {
        // A file without an identity cannot promise the same bytes twice.
        reply.set(header::CACHE_CONTROL, "private, no-store");
    } else if let Ok(modified) = meta.modified() {
        let etag = weak_etag(size, modified);
        reply.set(header::LAST_MODIFIED, &http_date(modified));
        reply.set(header::ETAG, &etag);
        if matches_etag(value(header::IF_NONE_MATCH), &etag) {
            reply.status = StatusCode::NOT_MODIFIED;
            reply.set(header::VARY, "Accept-Encoding");
            return reply;
        }
    }
    reply.set(header::ACCEPT_RANGES, "bytes");
    let (mut offset, mut len) = (0, size);
    let range = value(header::RANGE)
        .filter(|_| method == Method::GET && !request.contains_key(header::IF_RANGE));
    match range.and_then(|range| byte_range(range, size)) {
        Some(Range::Unsatisfiable) => {
            reply.status = StatusCode::RANGE_NOT_SATISFIABLE;
            reply.set(header::CONTENT_RANGE, &format!("bytes */{size}"));
            return reply;
        }
        Some(Range::Part { start, end }) => {
            reply.status = StatusCode::PARTIAL_CONTENT;
            reply.set(
                header::CONTENT_RANGE,
                &format!("bytes {start}-{end}/{size}"),
            );
            (offset, len) = (start, end - start + 1);
        }
        None => {}
    }
    reply.body = if len == 0 {
        Body::Bytes(Bytes::new())
    } else {
        Body::File { path, offset, len }
    };
    reply
}
