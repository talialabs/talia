//! The pinned browser, downloaded at its first use (`preview/PreviewBrowser.ts`).
//!
//! What is downloaded is run, so nothing is unpacked before its size and
//! SHA-256 are those of the pinned release.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt as _;
use futures_util::stream::BoxStream;
use http_body_util::{BodyDataStream, Empty};
use hyper::body::Bytes;
use hyper::header::{CONTENT_ENCODING, CONTENT_LENGTH};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use sha2::{Digest as _, Sha256};
use talia_prims::{Clock, UuidSource};
use tokio::io::AsyncWriteExt as _;
use tokio::sync::watch;

use super::unzip::{self, Fault};
use super::{BrowserError, VERSION, install_path, is_executable};

const EXECUTABLE: &str = "chrome-headless-shell";
/// How long one caller waits. Provider tool calls time out near 60s.
pub const WAIT: Duration = Duration::from_secs(45);
const DOWNLOAD_LIMIT: Duration = Duration::from_secs(15 * 60);
/// How long the server may take to be reached.
const CONNECT_LIMIT: Duration = Duration::from_secs(30);
/// How long a download may stand still, before its answer or between chunks.
const IDLE_LIMIT: Duration = Duration::from_secs(60);
/// A download this old was left by a server that stopped in the middle of it.
const STALE_AFTER_MS: i64 = 60 * 60_000;

const NO_DOWNLOAD: &str =
    "The download from storage.googleapis.com failed. Check this machine's network access.";
const NO_SAVE: &str = "Could not save the browser in T3's home directory.";
const NO_UNPACK: &str =
    "Could not unpack the browser. Check free disk space in T3's home directory.";

/// One archive of Chrome for Testing.
#[derive(Clone, Debug)]
pub struct Release {
    pub platform: &'static str,
    pub url: String,
    pub bytes: u64,
    pub sha256: String,
}

impl Release {
    /// The archive upstream pins for `platform`.
    #[must_use]
    pub fn pinned(platform: &'static str) -> Option<Self> {
        let (bytes, sha256) = match platform {
            "linux64" => (
                131_970_436,
                "698e182d4e1144476a76e1453057a7cd8b4a5532270ff8813942df620b02a802",
            ),
            "linux-arm64" => (
                130_065_932,
                "c9133d3f2ab193c266b6b5611e65d30813c8168896e15d00440df4030757bd00",
            ),
            "mac-arm64" => (
                105_866_992,
                "8f64b835cbc04ab0a6f6cf014fcf5b1acd97bc386045e96d5e3d8fddc9714a54",
            ),
            "mac-x64" => (
                112_225_692,
                "07deeee4d25bd2e561f7c5c215dd777e0d691f2088956f73d473323a8d3075a8",
            ),
            _ => return None,
        };
        Some(Self {
            platform,
            url: format!(
                "https://storage.googleapis.com/chrome-for-testing-public/{VERSION}/{platform}/chrome-headless-shell-{platform}.zip"
            ),
            bytes,
            sha256: sha256.to_owned(),
        })
    }
}

/// An answer to a request for an archive.
pub struct Download {
    /// What the server says it will send, when it sends the bytes as they are.
    pub length: Option<u64>,
    pub chunks: BoxStream<'static, Result<Bytes, String>>,
}

/// Where archives come from.
#[async_trait]
pub trait Archives: Send + Sync {
    /// Asks for `url`. `Err` says what went wrong, for the log.
    async fn get(&self, url: &str) -> Result<Download, String>;
}

type Pool = Client<HttpsConnector<HttpConnector>, Empty<Bytes>>;

/// Over HTTPS, with the system's certificates.
#[derive(Default)]
pub struct Online(OnceLock<Pool>);

#[allow(
    deprecated,
    reason = "ring: aws-lc-rs is a C library that takes minutes to build"
)]
fn connect() -> Result<Pool, String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut http = HttpConnector::new();
    http.set_connect_timeout(Some(CONNECT_LIMIT));
    http.enforce_http(false);
    let connector = HttpsConnectorBuilder::new()
        .with_provider_and_native_roots(provider)
        .map_err(|error| error.to_string())?
        .https_only()
        .enable_http1()
        .wrap_connector(http);
    Ok(Client::builder(TokioExecutor::new()).build(connector))
}

#[async_trait]
impl Archives for Online {
    async fn get(&self, url: &str) -> Result<Download, String> {
        // A certificate store that is not there yet may be by the next try.
        let pool = match self.0.get() {
            Some(pool) => pool,
            None => {
                let made = connect()?;
                self.0.get_or_init(|| made)
            }
        };
        let request = hyper::Request::get(url)
            .body(Empty::new())
            .map_err(|error| error.to_string())?;
        let response = pool
            .request(request)
            .await
            .map_err(|error| error.to_string())?;
        if !response.status().is_success() {
            return Err(format!("status {}", response.status()));
        }
        let headers = response.headers();
        let encoded = headers.get(CONTENT_ENCODING).is_some_and(|value| {
            !value
                .as_bytes()
                .trim_ascii()
                .eq_ignore_ascii_case(b"identity")
        });
        let length = headers
            .get(CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok()?.parse().ok())
            .filter(|_| !encoded);
        let chunks = BodyDataStream::new(response.into_body())
            .map(|chunk| chunk.map_err(|error| error.to_string()))
            .boxed();
        Ok(Download { length, chunks })
    }
}

#[derive(Default)]
struct Progress {
    downloaded: AtomicU64,
    unpacking: AtomicBool,
}

type Outcome = Option<Result<PathBuf, String>>;

/// Installs the browser once, however many ask.
pub struct Installer {
    base_dir: PathBuf,
    release: Option<Release>,
    archives: Arc<dyn Archives>,
    clock: Arc<dyn Clock>,
    uuids: Arc<dyn UuidSource>,
    progress: Arc<Progress>,
    /// The install that runs, or one whose end nobody has been told.
    running: Mutex<Option<watch::Receiver<Outcome>>>,
}

impl Installer {
    /// Installs `release` under `base_dir`; `None` where there is no build.
    #[must_use]
    pub fn new(
        base_dir: PathBuf,
        release: Option<Release>,
        archives: Arc<dyn Archives>,
        clock: Arc<dyn Clock>,
        uuids: Arc<dyn UuidSource>,
    ) -> Self {
        Self {
            base_dir,
            release,
            archives,
            clock,
            uuids,
            progress: Arc::default(),
            running: Mutex::new(None),
        }
    }

    /// The browser if it is there; nothing is downloaded.
    pub(crate) fn installed(&self) -> Option<PathBuf> {
        let path = install_path(&self.base_dir, self.release.as_ref()?.platform);
        is_executable(&path).then_some(path)
    }

    /// The installed browser, installing it first if need be. After `wait` the
    /// install goes on and the caller is told how far it is.
    pub async fn executable(&self, wait: Duration) -> Result<PathBuf, BrowserError> {
        let release = self.release.as_ref().ok_or(BrowserError::Unsupported {
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
        })?;
        let mut done = {
            let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(done) = running.as_ref() {
                done.clone()
            } else {
                let path = install_path(&self.base_dir, release.platform);
                if is_executable(&path) {
                    return Ok(path);
                }
                let (tell, done) = watch::channel(None);
                *running = Some(done.clone());
                self.start(release.clone(), tell);
                done
            }
        };
        // The match keeps the channel's read lock no longer than itself.
        let outcome = match tokio::time::timeout(wait, done.wait_for(Option::is_some)).await {
            Err(_) => return Err(self.installing(release)),
            Ok(Ok(outcome)) => outcome.clone(),
            Ok(Err(_)) => None,
        };
        // This install is over: the next caller starts afresh.
        let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        if running
            .as_ref()
            .is_some_and(|held| held.same_channel(&done))
        {
            *running = None;
        }
        outcome
            .unwrap_or_else(|| Err("The install stopped.".to_owned()))
            .map_err(BrowserError::Install)
    }

    fn installing(&self, release: &Release) -> BrowserError {
        let megabytes = |bytes: u64| (bytes + 500_000) / 1_000_000;
        BrowserError::Installing(if self.progress.unpacking.load(Ordering::Relaxed) {
            "unpacking".to_owned()
        } else {
            format!(
                "{} of {} MB downloaded",
                megabytes(self.progress.downloaded.load(Ordering::Relaxed)),
                megabytes(release.bytes)
            )
        })
    }

    fn start(&self, release: Release, tell: watch::Sender<Outcome>) {
        self.progress.downloaded.store(0, Ordering::Relaxed);
        self.progress.unpacking.store(false, Ordering::Relaxed);
        let job = Job {
            root: self
                .base_dir
                .join("tools/chrome-headless-shell")
                .join(release.platform),
            release,
            archives: Arc::clone(&self.archives),
            clock: Arc::clone(&self.clock),
            staging: format!(".install-{}", self.uuids.v4()),
            progress: Arc::clone(&self.progress),
        };
        tokio::spawn(async move {
            let outcome = job.run().await;
            if let Err(detail) = &outcome {
                tracing::warn!(detail, "the preview browser was not installed");
            }
            tell.send_replace(Some(outcome));
        });
    }
}

/// A staging directory, removed also when the download is given up, as when
/// the server stops.
struct Staging(PathBuf);

impl Drop for Staging {
    fn drop(&mut self) {
        // Nothing to do when it was removed already.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Versions in the order a person reads them: their numbers as numbers.
fn version_order(name: &str) -> Vec<(u64, String)> {
    name.split('.')
        .map(|part| (part.parse().unwrap_or_default(), part.to_owned()))
        .collect()
}

struct Job {
    /// `tools/chrome-headless-shell/<platform>`.
    root: PathBuf,
    release: Release,
    archives: Arc<dyn Archives>,
    clock: Arc<dyn Clock>,
    staging: String,
    progress: Arc<Progress>,
}

impl Job {
    async fn run(&self) -> Result<PathBuf, String> {
        // Beside the destination, so that publishing is one rename.
        let staging = self.root.join(&self.staging);
        tokio::fs::create_dir_all(&self.root)
            .await
            .map_err(|_| NO_SAVE.to_owned())?;
        self.sweep().await;
        // Before the directory, so that no moment has it without.
        let left = Staging(staging.clone());
        tokio::fs::create_dir(&staging)
            .await
            .map_err(|_| NO_SAVE.to_owned())?;
        let installed = self.stage(&staging).await;
        let _ = tokio::fs::remove_dir_all(&staging).await;
        drop(left);
        if installed.is_ok() {
            self.drop_old_versions().await;
        }
        installed
    }

    /// Removes other versions, but for the newest of them: a server that
    /// shares the home may still run it.
    async fn drop_old_versions(&self) {
        let Ok(mut entries) = tokio::fs::read_dir(&self.root).await else {
            return;
        };
        let mut others = Vec::new();
        while let Ok(Some(entry)) = entries.next_entry().await {
            let name = entry.file_name().to_string_lossy().into_owned();
            // Staging directories are the sweep's.
            if name != VERSION && !name.starts_with('.') {
                others.push((version_order(&name), entry.path()));
            }
        }
        others.sort();
        others.pop();
        for (_, old) in others {
            if let Err(error) = tokio::fs::remove_dir_all(&old).await {
                tracing::warn!(%error, "could not remove an old preview browser");
            }
        }
    }

    /// Removes what earlier downloads left.
    async fn sweep(&self) {
        let Ok(mut entries) = tokio::fs::read_dir(&self.root).await else {
            return;
        };
        while let Ok(Some(entry)) = entries.next_entry().await {
            if !entry.file_name().to_string_lossy().starts_with(".install-") {
                continue;
            }
            let written = entry
                .metadata()
                .await
                .ok()
                .and_then(|info| info.modified().ok())
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .and_then(|since| i64::try_from(since.as_millis()).ok());
            if written.is_some_and(|at| self.clock.now_millis() - at >= STALE_AFTER_MS) {
                let _ = tokio::fs::remove_dir_all(entry.path()).await;
            }
        }
    }

    async fn stage(&self, staging: &Path) -> Result<PathBuf, String> {
        let archive = staging.join("download.zip");
        let unpacked = staging.join("browser");
        tokio::time::timeout(DOWNLOAD_LIMIT, self.download(&archive))
            .await
            .map_err(|_| NO_DOWNLOAD.to_owned())??;
        self.progress.unpacking.store(true, Ordering::Relaxed);
        let prefix = format!("chrome-headless-shell-{}/", self.release.platform);
        let (from, to) = (archive, unpacked.clone());
        tokio::task::spawn_blocking(move || unzip::unpack(&from, &to, &prefix, EXECUTABLE))
            .await
            .map_err(|_| NO_UNPACK.to_owned())?
            .map_err(|fault| match fault {
                Fault::Unsafe => "The archive contains an unexpected or unsafe entry.".to_owned(),
                Fault::Missing => "The archive does not contain chrome-headless-shell.".to_owned(),
                Fault::Io(error) => {
                    tracing::warn!(%error, "the preview browser was not unpacked");
                    NO_UNPACK.to_owned()
                }
            })?;
        let destination = self.root.join(VERSION);
        let program = destination.join(EXECUTABLE);
        // Another server that shares the home may have installed it meanwhile,
        // and be running it.
        if is_executable(&program) {
            return Ok(program);
        }
        // Something there that could not be run.
        let _ = tokio::fs::remove_dir_all(&destination).await;
        match tokio::fs::rename(&unpacked, &destination).await {
            Err(_) if !is_executable(&program) => Err(NO_SAVE.to_owned()),
            _ => Ok(program),
        }
    }

    async fn download(&self, to: &Path) -> Result<(), String> {
        let failed = |error: String| {
            tracing::warn!(error, url = self.release.url, "the download failed");
            NO_DOWNLOAD.to_owned()
        };
        let idle = |_| failed(format!("nothing arrived for {}s", IDLE_LIMIT.as_secs()));
        let mut download = tokio::time::timeout(IDLE_LIMIT, self.archives.get(&self.release.url))
            .await
            .map_err(idle)?
            .map_err(failed)?;
        let pinned = self.release.bytes;
        if download.length.is_some_and(|length| length != pinned) {
            return Err("The download size did not match the pinned release.".to_owned());
        }
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(to)
            .await
            .map_err(|_| NO_SAVE.to_owned())?;
        let mut hash = Sha256::new();
        let mut received = 0_u64;
        while let Some(chunk) = tokio::time::timeout(IDLE_LIMIT, download.chunks.next())
            .await
            .map_err(idle)?
        {
            let chunk = chunk.map_err(failed)?;
            received += chunk.len() as u64;
            self.progress.downloaded.store(received, Ordering::Relaxed);
            if received > pinned {
                return Err("The download was larger than the pinned release.".to_owned());
            }
            hash.update(&chunk);
            file.write_all(&chunk)
                .await
                .map_err(|_| NO_SAVE.to_owned())?;
        }
        file.flush().await.map_err(|_| NO_SAVE.to_owned())?;
        let hash: String = hash
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if received != pinned || hash != self.release.sha256 {
            return Err(
                "The download failed its size or SHA-256 check. Nothing was installed.".to_owned(),
            );
        }
        Ok(())
    }
}
