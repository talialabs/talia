//! Uploading an attachment: a signed URL over RPC, then the bytes over HTTP
//! (`assets/AttachmentUpload.ts`, `http.ts:924-981`).

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::body::Body as AxumBody;
use axum::http::{HeaderMap, StatusCode, header};
use futures_util::StreamExt as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use talia_app::{BodyDeadline, Route, RpcError};
use talia_prims::Clock;
use talia_prims::clock::timeout;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::Web;
use crate::input::Fields;
use crate::reply::Reply;
use crate::store;

pub(crate) const ROUTE: &str = "/api/attachments/upload/";

const URL_TTL_MILLIS: i64 = 10 * 60_000;
pub(crate) const SWEEP_INTERVAL_MILLIS: i64 = 15 * 60_000;
const MAX_IMAGE_BYTES: u64 = 10 * 1024 * 1024;
/// The usual cap of a file. Larger ones need a direct connection.
pub(crate) const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
const MAX_DIRECT_FILE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// How long a large upload may send nothing before it is given up.
const STALL: Duration = Duration::from_secs(5 * 60);
/// How long a stop waits for uploads to clear up after themselves.
const STOP: Duration = Duration::from_secs(5);
const IMAGE_TYPES: [&str; 4] = ["image/gif", "image/jpeg", "image/png", "image/webp"];

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Type {
    Image,
    File,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Claims {
    version: u8,
    kind: String,
    #[serde(rename = "type")]
    kind_of: Type,
    attachment_id: String,
    name: String,
    mime_type: String,
    size_bytes: u64,
    expires_at: i64,
}

const KIND: &str = "attachment-upload";

/// `isSvgAttachment`.
fn is_svg(name: &str, mime_type: &str) -> bool {
    let mime_type = mime_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let generic = matches!(
        mime_type.as_str(),
        "" | "application/octet-stream"
            | "binary/octet-stream"
            | "application/unknown"
            | "video/mp2t"
            | "video/vnd.dlna.mpeg-tts"
    );
    mime_type == "image/svg+xml" || (generic && name.to_lowercase().ends_with(".svg"))
}

fn internal(error: impl std::fmt::Display) -> RpcError {
    tracing::error!(%error, "could not issue an attachment URL");
    RpcError::Die("Failed to load the attachment upload signing key.".to_owned())
}

/// `attachments.createUploadUrl`.
pub(crate) async fn create_url(web: &Web, payload: &Value) -> Result<Value, RpcError> {
    let input = Fields::of(payload)?;
    let kind_of = match input.optional("type")? {
        Some("file") => Type::File,
        _ => Type::Image,
    };
    let name = input.name("name", 255)?;
    let (mime_type, size_bytes) = match kind_of {
        Type::Image => {
            let mime_type = input.string("mimeType")?;
            if !IMAGE_TYPES.contains(&mime_type) {
                let choices: Vec<String> = IMAGE_TYPES.iter().map(|t| format!("\"{t}\"")).collect();
                return Err(RpcError::Die(format!(
                    "Expected {}\n  at [\"mimeType\"]",
                    choices.join(" | ")
                )));
            }
            (mime_type, input.integer("sizeBytes", 1, MAX_IMAGE_BYTES)?)
        }
        Type::File => (
            input.name("mimeType", 100)?,
            input.integer("sizeBytes", 1, MAX_DIRECT_FILE_BYTES)?,
        ),
    };

    let now = web.env.get().clock.now_millis();
    web.sweep_pending(now).await;

    let name = if kind_of == Type::File
        && is_svg(name, mime_type)
        && !name.to_lowercase().ends_with(".svg")
    {
        format!("{name}.svg")
    } else {
        name.to_owned()
    };
    let extension = (kind_of == Type::File).then(|| store::file_extension(&name));
    let attachment_id = format!(
        "{}-{}{}",
        store::PENDING,
        web.env.get().uuids.v4(),
        store::id_suffix(extension.as_deref())
    );
    let expires_at = now + URL_TTL_MILLIS;
    let claims = talia_json::to_vec(&Claims {
        version: 1,
        kind: KIND.to_owned(),
        kind_of,
        attachment_id: attachment_id.clone(),
        name,
        mime_type: mime_type.to_owned(),
        size_bytes,
        expires_at,
    })
    .map_err(internal)?;
    let token = web.signer.token(&claims).await.map_err(internal)?;
    Ok(json!({
        "attachmentId": attachment_id,
        "relativeUrl": format!("{ROUTE}{token}"),
        "expiresAt": expires_at,
    }))
}

/// `attachments.delete`: only an upload no thread has claimed.
pub(crate) async fn delete(web: &Web, payload: &Value) -> Result<Value, RpcError> {
    let id = Fields::of(payload)?.name("attachmentId", 256)?;
    if store::parse_id(id).is_some_and(|parsed| parsed.segment == store::PENDING)
        && let Some(path) = store::path_by_id(&web.attachments_dir(), id).await
    {
        store::remove(&path).await;
    }
    Ok(Value::Null)
}

async fn claims(web: &Web, token: &str) -> Option<Claims> {
    let mut parts = token.split('.');
    let payload = parts.next().filter(|p| !p.is_empty())?;
    let signature = parts.next().filter(|p| !p.is_empty())?;
    if parts.next().is_some_and(|extra| !extra.is_empty()) {
        return None;
    }
    let claims = web.signer.open(payload, signature).await?;
    let claims: Claims = serde_json::from_slice(&claims).ok()?;
    let usable = claims.version == 1
        && claims.kind == KIND
        && claims.expires_at > web.env.get().clock.now_millis();
    usable.then_some(claims)
}

/// The uploads under way, so that a stop can end them and wait until they have
/// removed what they wrote.
#[derive(Default)]
pub(crate) struct Uploads {
    stop: CancellationToken,
    running: TaskTracker,
}

impl Uploads {
    pub(crate) async fn stop(&self, clock: &dyn Clock) {
        self.stop.cancel();
        self.running.close();
        if timeout(clock, STOP, self.running.wait()).await.is_none() {
            tracing::warn!("an upload was still being written at the stop");
        }
    }
}

/// How the request of an upload came in.
pub(crate) struct Incoming<'a> {
    pub route: Route,
    /// The server's limit on the time the body takes.
    pub deadline: Option<&'a BodyDeadline>,
}

/// A part file that goes with the upload that wrote it, also when the upload is
/// dropped half way.
struct Part(PathBuf);

impl Drop for Part {
    fn drop(&mut self) {
        // One that was published is another name of the same file, or gone.
        let _ = std::fs::remove_file(&self.0);
    }
}

/// `POST /api/attachments/upload/<token>`.
pub(crate) async fn receive(
    web: &Web,
    token: &str,
    headers: &HeaderMap,
    incoming: Incoming<'_>,
    body: AxumBody,
) -> Reply {
    if token.is_empty() {
        return Reply::not_found();
    }
    let Some(claims) = claims(web, token).await else {
        return Reply::not_found();
    };
    let declared = headers.get(header::CONTENT_LENGTH);
    if declared.is_some_and(|value| {
        value.to_str().ok().and_then(|v| v.parse::<u64>().ok()) != Some(claims.size_bytes)
    }) {
        return Reply::text(
            StatusCode::BAD_REQUEST,
            "Content-Length must match the upload size.",
        );
    }
    if let Some(deadline) = incoming.deadline {
        deadline.vouch();
    }
    let large = claims.size_bytes > MAX_FILE_BYTES;
    // A relay or tunnel has its own limit, and the bytes travel on this request.
    if large && incoming.route == Route::Relayed {
        return Reply::text(
            StatusCode::PAYLOAD_TOO_LARGE,
            "This connection accepts files up to 50 MB.",
        );
    }

    let extension = match claims.kind_of {
        Type::File => store::file_extension(&claims.name),
        Type::Image => store::image_extension(&claims.mime_type, Some(&claims.name)).to_owned(),
    };
    let directory = web.attachments_dir();
    let file_name = format!("{}{extension}", claims.attachment_id);
    let target = directory.join(&file_name);
    // Made first, so that a new folder gets its free space checked too.
    if let Err(error) = tokio::fs::create_dir_all(&directory).await {
        return failed(&error);
    }
    let _room = if large {
        match web.room.take(&directory, claims.size_bytes).await {
            Some(claim) => Some(claim),
            None => {
                return Reply::text(
                    StatusCode::INSUFFICIENT_STORAGE,
                    "Not enough disk space for this file.",
                );
            }
        }
    } else {
        None
    };
    // Taken: it may now take as long as it takes, while it keeps coming.
    if let Some(deadline) = incoming.deadline.filter(|_| large) {
        deadline.lift();
    }
    let part = directory.join(format!("{file_name}.{}.part", web.env.get().uuids.v4()));
    let clock = web.env.get().clock.clone();
    let limits = Limits {
        stall: large.then_some((clock.as_ref(), STALL)),
        stop: &web.uploads.stop,
    };
    let running = web.uploads.running.token();
    let stored = write_and_publish(part, &target, claims.size_bytes, limits, body).await;
    drop(running);
    match stored {
        Ok(Stored::Done) => {
            // The text of a document is ready before a message names it.
            web.documents().ensure(&target).await;
            Reply::empty(StatusCode::NO_CONTENT)
        }
        Ok(Stored::Short(received)) => Reply::text(
            StatusCode::BAD_REQUEST,
            format!("Body was {received} bytes, expected {}.", claims.size_bytes),
        ),
        Ok(Stored::Other) => Reply::text(StatusCode::CONFLICT, "Attachment already uploaded."),
        Err(error) => failed(&error),
    }
}

fn failed(error: &io::Error) -> Reply {
    tracing::error!(%error, "could not store an upload");
    Reply::text(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Failed to persist upload.",
    )
}

enum Stored {
    Done,
    /// The body had this many bytes (or more), not the announced number.
    Short(u64),
    /// Other content is already under this id.
    Other,
}

/// What ends the reading of a body before its end.
struct Limits<'a> {
    /// How long nothing may arrive.
    stall: Option<(&'a dyn Clock, Duration)>,
    stop: &'a CancellationToken,
}

/// The file and its guard are made in one step, so that an upload dropped
/// meanwhile leaves no empty file behind.
async fn create_part(path: PathBuf) -> io::Result<(tokio::fs::File, Part)> {
    let made = tokio::task::spawn_blocking(move || {
        let file = std::fs::File::create(&path)?;
        Ok::<_, io::Error>((file, Part(path)))
    });
    let (file, part) = made.await.map_err(io::Error::other)??;
    Ok((tokio::fs::File::from_std(file), part))
}

/// The body goes to the disk as it arrives, never all of it in memory.
async fn write_and_publish(
    path: PathBuf,
    target: &Path,
    size: u64,
    limits: Limits<'_>,
    body: AxumBody,
) -> io::Result<Stored> {
    let (mut file, part) = create_part(path).await?;
    let part = part.0.as_path();
    let mut received: u64 = 0;
    let mut chunks = body.into_data_stream();
    loop {
        let arriving = async {
            match limits.stall {
                Some((clock, limit)) => timeout(clock, limit, chunks.next())
                    .await
                    .ok_or_else(|| io::Error::from(io::ErrorKind::TimedOut)),
                None => Ok(chunks.next().await),
            }
        };
        let next = tokio::select! {
            biased;
            () = limits.stop.cancelled() => {
                return Err(io::Error::from(io::ErrorKind::Interrupted));
            }
            next = arriving => next?,
        };
        let Some(chunk) = next else {
            break;
        };
        let chunk = chunk.map_err(io::Error::other)?;
        received += chunk.len() as u64;
        if received > size {
            break;
        }
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    drop(file);
    if received != size {
        return Ok(Stored::Short(received));
    }
    // Publishing without replacing keeps an upload immutable.
    match tokio::fs::hard_link(part, target).await {
        Ok(()) => return Ok(Stored::Done),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(_) => match copy_new(part, target).await {
            Ok(()) => return Ok(Stored::Done),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        },
    }
    let same = tokio::fs::metadata(target).await?.len() == size
        && digest(part).await? == digest(target).await?;
    Ok(if same { Stored::Done } else { Stored::Other })
}

/// For a file system without hard links.
async fn copy_new(from: &Path, to: &Path) -> io::Result<()> {
    let mut source = tokio::fs::File::open(from).await?;
    let mut target = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)
        .await?;
    tokio::io::copy(&mut source, &mut target).await?;
    target.flush().await
}

async fn digest(path: &Path) -> io::Result<[u8; 32]> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut hash = Sha256::new();
    let mut chunk = vec![0; 64 * 1024];
    loop {
        let read = file.read(&mut chunk).await?;
        if read == 0 {
            return Ok(hash.finalize().into());
        }
        hash.update(&chunk[..read]);
    }
}
