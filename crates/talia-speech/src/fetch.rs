//! SECURITY: everything this server fetches to load or to run comes through
//! here, and is compared with a length and a digest written into the program
//! before it takes its final name. What does not match is deleted. An address
//! comes from the program too, never from a request; a redirect may lead on
//! (Hugging Face and GitHub send to their own file servers), but only over
//! `https`, and what comes back still has to match.
//!
//! A download goes to `<name>.part` and continues from there later, as
//! `SpeechModelStore.ts` does it.

use std::fmt::Write as _;
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use http_body_util::{BodyExt as _, Full};
use hyper::body::{Bytes, Incoming};
use hyper::header::{CONTENT_LENGTH, CONTENT_RANGE, LOCATION, RANGE, USER_AGENT};
use hyper::{Request, Response, StatusCode};
use sha2::{Sha256, Sha512};
use talia_app::Need;
use talia_kernel::Env;
use talia_prims::clock;

use crate::cloud::net::{self, Pool};

/// Attempts that receive nothing before a download gives up.
const ATTEMPTS: u32 = 3;
/// How long a server may send nothing.
const SILENCE: Duration = Duration::from_secs(300);
/// The most redirects one request follows.
const REDIRECTS: u32 = 10;

/// What a file must hash to.
#[derive(Clone, Debug)]
pub(crate) enum Digest {
    /// In hex, as upstream's catalogs have it.
    Sha256(String),
    /// In base64, as a package registry's lockfile has it.
    Sha512(String),
}

/// A file somewhere else.
#[derive(Clone, Debug)]
pub(crate) struct Remote {
    pub url: String,
    pub size: u64,
    pub digest: Digest,
}

/// How far a download is.
#[derive(Debug, Default)]
pub(crate) struct Progress {
    pub downloaded: AtomicU64,
    pub verifying: AtomicBool,
    /// What the files before the one being fetched came to.
    pub before: AtomicU64,
}

impl Progress {
    fn set(&self, downloaded: u64) {
        let before = self.before.load(Ordering::Relaxed);
        self.downloaded
            .store(before + downloaded, Ordering::Relaxed);
        self.verifying.store(false, Ordering::Relaxed);
    }

    fn verify(&self) {
        self.verifying.store(true, Ordering::Relaxed);
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum FetchError {
    #[error("the server answered {0}")]
    Status(u16),
    #[error("the server sent another part of the file than was asked for")]
    Range,
    #[error("the server sent another number of bytes than the file has")]
    Size,
    #[error("what was received is not the file")]
    Verification,
    #[error("the server was not reached")]
    Unreachable(Option<&'static str>),
    #[error("the connection was interrupted")]
    Interrupted(Option<&'static str>),
    #[error("the file could not be written: {0}")]
    Disk(#[from] io::Error),
}

impl FetchError {
    /// What a person is told (`describeSpeechModelDownloadFailure`): nothing
    /// of addresses or paths.
    pub(crate) fn detail(&self) -> Option<String> {
        Some(match self {
            Self::Status(status) => {
                format!("The model download server answered with HTTP {status}.")
            }
            Self::Verification => {
                "The downloaded model failed integrity verification. Try downloading it again."
                    .to_owned()
            }
            Self::Range | Self::Size => {
                "The model download returned unexpected data. Try downloading it again.".to_owned()
            }
            Self::Unreachable(Some(code)) => {
                format!("Could not reach the model download server ({code}).")
            }
            Self::Unreachable(None) => "Could not reach the model download server. \
                 Check this environment's connection and try again."
                .to_owned(),
            Self::Interrupted(Some(code)) => format!(
                "The model download connection was interrupted ({code}). Try downloading it again."
            ),
            Self::Interrupted(None) => {
                "The model download connection was interrupted. Try downloading it again."
                    .to_owned()
            }
            Self::Disk(error) => match error.kind() {
                io::ErrorKind::StorageFull => {
                    "Not enough disk space on this environment to save the model.".to_owned()
                }
                io::ErrorKind::ReadOnlyFilesystem => {
                    "The model directory on this environment is read-only.".to_owned()
                }
                io::ErrorKind::PermissionDenied => {
                    "This environment does not have permission to write the model file.".to_owned()
                }
                _ => return None,
            },
        })
    }

    /// What a person is told when it was the engine that did not come.
    pub(crate) fn engine_detail(&self) -> Option<String> {
        let detail = self.detail()?;
        Some(format!(
            "The speech engine could not be installed. {detail}"
        ))
    }

    /// Whether the bytes kept are worthless: they did not match. After an error
    /// status they stay.
    fn spoils(&self) -> bool {
        matches!(self, Self::Range | Self::Size | Self::Verification)
    }

    /// Whether another attempt could go on from where this one stopped.
    fn resumable(&self) -> bool {
        matches!(
            self,
            Self::Unreachable(_) | Self::Interrupted(_) | Self::Disk(_)
        )
    }
}

/// The socket error under `error`, by Node's name for it.
fn code(error: &(dyn std::error::Error + 'static)) -> Option<&'static str> {
    let mut next = Some(error);
    while let Some(error) = next {
        if let Some(io) = error.downcast_ref::<io::Error>() {
            let named = match io.kind() {
                io::ErrorKind::ConnectionRefused => Some("ECONNREFUSED"),
                io::ErrorKind::ConnectionReset => Some("ECONNRESET"),
                io::ErrorKind::TimedOut => Some("ETIMEDOUT"),
                io::ErrorKind::NetworkUnreachable => Some("ENETUNREACH"),
                _ => None,
            };
            if named.is_some() {
                return named;
            }
        }
        next = error.source();
    }
    None
}

/// The client downloads are made with.
pub(crate) struct Fetcher {
    /// A test's server, which gets `<origin>/<host><path>` for each request.
    fake: Option<String>,
    env: Need<Env>,
    client: OnceLock<Option<Pool>>,
}

impl Fetcher {
    pub(crate) fn new(fake: Option<String>, env: Need<Env>) -> Self {
        Self {
            fake,
            env,
            client: OnceLock::new(),
        }
    }

    /// The response to `url` from `offset` on, after its redirects.
    async fn get(&self, url: &str, offset: u64) -> Result<Response<Incoming>, FetchError> {
        let client = self
            .client
            .get_or_init(|| net::client(Arc::clone(&self.env.get().clock)))
            .as_ref()
            .ok_or(FetchError::Unreachable(None))?;
        let mut url = url::Url::parse(url).map_err(|_| FetchError::Unreachable(None))?;
        for _ in 0..=REDIRECTS {
            if url.scheme() != "https" {
                return Err(FetchError::Unreachable(None));
            }
            let target = match (&self.fake, url.as_str().strip_prefix("https://")) {
                (Some(origin), Some(rest)) => format!("{origin}/{rest}"),
                _ => url.as_str().to_owned(),
            };
            let mut request = Request::get(target).header(USER_AGENT, "talia");
            if offset > 0 {
                request = request.header(RANGE, format!("bytes={offset}-"));
            }
            let request = request
                .body(Full::new(Bytes::new()))
                .map_err(|_| FetchError::Unreachable(None))?;
            let answered = client.request(request);
            let response = clock::timeout(self.env.get().clock.as_ref(), SILENCE, answered)
                .await
                .ok_or(FetchError::Unreachable(Some("ETIMEDOUT")))?
                .map_err(|error| FetchError::Unreachable(code(&error)))?;
            let redirect = matches!(
                response.status(),
                StatusCode::MOVED_PERMANENTLY
                    | StatusCode::FOUND
                    | StatusCode::SEE_OTHER
                    | StatusCode::TEMPORARY_REDIRECT
                    | StatusCode::PERMANENT_REDIRECT
            );
            let location = response.headers().get(LOCATION);
            let location = location.and_then(|value| value.to_str().ok());
            match location.filter(|_| redirect) {
                Some(location) => {
                    url = url
                        .join(location)
                        .map_err(|_| FetchError::Unreachable(None))?;
                }
                None => return Ok(response),
            }
        }
        Err(FetchError::Unreachable(None))
    }

    /// One request, appended to `partial` from `offset`. Says how long the file
    /// now is.
    async fn attempt(
        &self,
        remote: &Remote,
        partial: &Path,
        offset: u64,
        progress: &Progress,
    ) -> Result<u64, FetchError> {
        let response = self.get(&remote.url, offset).await?;
        let status = response.status();
        let resumed = offset > 0 && status == StatusCode::PARTIAL_CONTENT;
        if !resumed && status != StatusCode::OK {
            return Err(FetchError::Status(status.as_u16()));
        }
        let header = |name| response.headers().get(name).and_then(|v| v.to_str().ok());
        if resumed && !range_is(header(CONTENT_RANGE), offset, remote.size) {
            return Err(FetchError::Range);
        }
        let start = if resumed { offset } else { 0 };
        let announced = header(CONTENT_LENGTH).and_then(|value| value.parse::<u64>().ok());
        if announced.is_some_and(|length| length != remote.size - start) {
            return Err(FetchError::Size);
        }
        // Written without waiting on another thread: what is counted is on disk
        // however soon the download is given up, so that going on from the
        // file's length is right.
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(resumed)
            .truncate(!resumed)
            .mode(0o600)
            .open(partial)?;
        let mut downloaded = start;
        progress.set(downloaded);
        let mut body = response.into_body();
        let clock = Arc::clone(&self.env.get().clock);
        loop {
            let frame = clock::timeout(clock.as_ref(), SILENCE, body.frame()).await;
            let frame = match frame {
                None => return Err(FetchError::Interrupted(Some("ETIMEDOUT"))),
                Some(None) => break,
                Some(Some(Err(error))) => return Err(FetchError::Interrupted(code(&error))),
                Some(Some(Ok(frame))) => frame,
            };
            let Ok(chunk) = frame.into_data() else {
                continue;
            };
            downloaded += chunk.len() as u64;
            if downloaded > remote.size {
                return Err(FetchError::Size);
            }
            file.write_all(&chunk)?;
            progress.set(downloaded);
        }
        Ok(downloaded)
    }

    async fn resume(
        &self,
        remote: &Remote,
        partial: &Path,
        progress: &Progress,
    ) -> Result<(), FetchError> {
        // Only attempts that receive nothing count.
        let mut failures = 0;
        loop {
            let offset = length(partial).await;
            if offset == remote.size {
                break;
            }
            if offset > remote.size {
                tokio::fs::remove_file(partial).await?;
                continue;
            }
            let result = self.attempt(remote, partial, offset, progress).await;
            let error = match result {
                Ok(downloaded) if downloaded == remote.size => break,
                Ok(_) => None,
                Err(error) if error.resumable() => Some(error),
                Err(error) => return Err(error),
            };
            failures = if length(partial).await > offset {
                0
            } else {
                failures + 1
            };
            if failures < ATTEMPTS {
                continue;
            }
            match error {
                Some(error) => return Err(error),
                // Short each time: the check below says so.
                None => break,
            }
        }
        progress.verify();
        if matches(partial, remote.size, &remote.digest).await {
            Ok(())
        } else {
            Err(FetchError::Verification)
        }
    }

    /// Fetches `remote` into `path`, which exists only once it is the file.
    pub(crate) async fn download(
        &self,
        remote: &Remote,
        path: &Path,
        progress: &Progress,
    ) -> Result<(), FetchError> {
        let partial = partial_of(path);
        if let Err(error) = self.resume(remote, &partial, progress).await {
            if error.spoils() {
                let _ = tokio::fs::remove_file(&partial).await;
            }
            return Err(error);
        }
        tokio::fs::rename(&partial, path).await?;
        Ok(())
    }
}

/// Where a download of `path` is kept while it is not whole.
pub(crate) fn partial_of(path: &Path) -> PathBuf {
    let mut partial = path.as_os_str().to_owned();
    partial.push(".part");
    PathBuf::from(partial)
}

async fn length(path: &Path) -> u64 {
    tokio::fs::metadata(path).await.map_or(0, |file| file.len())
}

/// `bytes <offset>-<size - 1>/<size>`.
fn range_is(header: Option<&str>, offset: u64, size: u64) -> bool {
    let wanted = format!("bytes {offset}-{}/{size}", size.saturating_sub(1));
    header == Some(wanted.as_str())
}

fn hash<D: sha2::Digest>(path: &Path) -> io::Result<Vec<u8>> {
    use std::io::Read as _;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = D::new();
    let mut block = vec![0; 1 << 16];
    loop {
        let read = file.read(&mut block)?;
        if read == 0 {
            return Ok(hasher.finalize().to_vec());
        }
        hasher.update(&block[..read]);
    }
}

/// Whether the file at `path` hashes to `digest`. It blocks.
pub(crate) fn hashes_to(path: &Path, digest: &Digest) -> bool {
    match digest {
        Digest::Sha256(wanted) => hash::<Sha256>(path).is_ok_and(|got| {
            let mut hex = String::new();
            for byte in got {
                let _ = write!(hex, "{byte:02x}");
            }
            hex == *wanted
        }),
        Digest::Sha512(wanted) => {
            hash::<Sha512>(path).is_ok_and(|got| STANDARD.encode(got) == *wanted)
        }
    }
}

/// Whether `path` is a file of `size` bytes with this digest.
async fn matches(path: &Path, size: u64, digest: &Digest) -> bool {
    let (path, digest) = (path.to_owned(), digest.clone());
    let checked = tokio::task::spawn_blocking(move || {
        std::fs::metadata(&path).is_ok_and(|file| file.is_file() && file.len() == size)
            && hashes_to(&path, &digest)
    });
    checked.await.unwrap_or(false)
}
