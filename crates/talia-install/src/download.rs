//! All that is fetched from the network: the release manifest and the release
//! itself (the HTTP part of `AntigravityInstallation.ts`). Nothing here runs,
//! unpacks or removes anything.

use std::io;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt as _, Empty};
use hyper::body::{Bytes, Incoming};
use hyper::header::{CONTENT_LENGTH, CONTENT_RANGE, LOCATION, RANGE, USER_AGENT};
use hyper::{Request, Response, StatusCode};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use talia_prims::{Clock, clock};
use tokio::io::AsyncWriteExt as _;
use url::Url;

/// A connection that brings nothing for this long has broken off (the limit of
/// Node's `fetch`).
const SILENT: Duration = Duration::from_secs(300);
/// Attempts that bring nothing new before a download is given up.
const STALLED_RETRIES: u32 = 3;
const REDIRECTS: usize = 10;
/// Progress is told this often.
const PROGRESS_MS: i64 = 250;

#[derive(Debug, thiserror::Error)]
pub enum Failed {
    /// The connection was not made or broke off; worth another try.
    #[error("the transfer broke off: {0}")]
    Interrupted(String),
    #[error("the server answered {0}")]
    Refused(String),
    #[error("the server answered HTTP {0}")]
    Status(u16),
    #[error("the download is larger than allowed")]
    TooLarge,
    #[error(transparent)]
    Disk(#[from] io::Error),
}

pub struct Http {
    client: Client<HttpsConnector<HttpConnector>, Empty<Bytes>>,
    /// Whether this machine may be spoken to without TLS.
    local: bool,
    /// Whether a download of which nothing has arrived is tried again.
    retries_unbegun: bool,
}

/// What `future` brings, unless the connection stays silent too long.
async fn heard<F: Future>(clock: &dyn Clock, future: F) -> Result<F::Output, Failed> {
    let answer = clock::timeout(clock, SILENT, future).await;
    answer.ok_or_else(|| Failed::Interrupted("nothing arrived for five minutes".to_owned()))
}

/// HTTPS; or, where `local` says that the releases are asked of a server on
/// this machine (the tests'), plain HTTP to it.
fn may_fetch(url: &Url, local: bool) -> bool {
    match url.scheme() {
        "https" => true,
        "http" => local && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]")),
        _ => false,
    }
}

impl Http {
    /// Nothing if this machine has no TLS roots.
    #[must_use]
    #[allow(
        deprecated,
        reason = "ring: aws-lc-rs is a C library that takes minutes to build"
    )]
    pub fn new(local: bool) -> Option<Self> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let connector = HttpsConnectorBuilder::new()
            .with_provider_and_native_roots(provider)
            .ok()?
            .https_or_http()
            .enable_http1()
            .build();
        let client = Client::builder(TokioExecutor::new()).build(connector);
        Some(Self {
            client,
            local,
            retries_unbegun: true,
        })
    }

    /// Gives a download up at once when it fails before a byte of it is here,
    /// as upstream's Codex does. One that has begun is still taken up again.
    #[must_use]
    pub fn giving_up_unbegun(mut self) -> Self {
        self.retries_unbegun = false;
        self
    }

    /// The answer to a `GET`, after its redirects; only a successful one.
    async fn get(&self, url: &str, range_from: u64) -> Result<Response<Incoming>, Failed> {
        let mut url = Url::parse(url).map_err(|error| Failed::Refused(error.to_string()))?;
        for _ in 0..REDIRECTS {
            if !may_fetch(&url, self.local) {
                return Err(Failed::Refused(format!("with a {} address", url.scheme())));
            }
            let mut request = Request::get(url.as_str()).header(USER_AGENT, "talia");
            if range_from > 0 {
                request = request.header(RANGE, format!("bytes={range_from}-"));
            }
            let request = request
                .body(Empty::new())
                .map_err(|error| Failed::Refused(error.to_string()))?;
            let response = self
                .client
                .request(request)
                .await
                .map_err(|error| Failed::Interrupted(error.to_string()))?;
            let status = response.status();
            if status.is_redirection() {
                let target = response.headers().get(LOCATION);
                let target = target.and_then(|it| it.to_str().ok());
                url = target
                    .and_then(|it| url.join(it).ok())
                    .ok_or_else(|| Failed::Refused(format!("HTTP {}", status.as_u16())))?;
                continue;
            }
            if !status.is_success() {
                return Err(Failed::Status(status.as_u16()));
            }
            return Ok(response);
        }
        Err(Failed::Refused("with too many redirects".to_owned()))
    }

    /// A small JSON document.
    ///
    /// # Errors
    /// Why it could not be had.
    pub async fn json(&self, url: &str, limit: usize) -> Result<serde_json::Value, Failed> {
        let text = self.bytes(url, limit).await?;
        serde_json::from_slice(&text).map_err(|error| Failed::Refused(error.to_string()))
    }

    /// A small document.
    ///
    /// # Errors
    /// Why it could not be had.
    pub async fn bytes(&self, url: &str, limit: usize) -> Result<Vec<u8>, Failed> {
        let mut body = self.get(url, 0).await?.into_body();
        let mut text = Vec::new();
        while let Some(frame) = body.frame().await {
            let frame = frame.map_err(|error| Failed::Interrupted(error.to_string()))?;
            if let Ok(data) = frame.into_data() {
                if text.len() + data.len() > limit {
                    return Err(Failed::TooLarge);
                }
                text.extend_from_slice(&data);
            }
        }
        Ok(text)
    }

    /// Writes what `url` holds into the new file `to`, of at most `limit`
    /// bytes. A connection that drops is taken up where it broke off while
    /// bytes keep arriving; attempts that bring nothing back off and are given
    /// up after three. `progress` hears how much is there and, when the server
    /// says, how much there will be.
    ///
    /// # Errors
    /// Why it could not be had. What has arrived stays in `to`.
    pub async fn to_file(
        &self,
        url: &str,
        to: &Path,
        limit: u64,
        clock: &dyn Clock,
        progress: &(dyn Fn(u64, Option<u64>) + Sync),
    ) -> Result<(), Failed> {
        let mut downloaded = 0;
        let mut stalled = 0;
        let mut told_at = clock.now_millis();
        loop {
            let before = downloaded;
            let attempt = async {
                let resume_from = match tokio::fs::metadata(to).await {
                    Ok(info) => info.len(),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
                    Err(error) => return Err(Failed::Disk(error)),
                };
                let response = heard(clock, self.get(url, resume_from)).await??;
                let header = |name| {
                    let value = response.headers().get(name);
                    value.and_then(|it| it.to_str().ok()).map(str::to_owned)
                };
                // A server that ignores Range answers 200 with the whole file.
                let resumed = resume_from > 0
                    && response.status() == StatusCode::PARTIAL_CONTENT
                    && header(CONTENT_RANGE)
                        .is_some_and(|it| it.starts_with(&format!("bytes {resume_from}-")));
                downloaded = if resumed { resume_from } else { 0 };
                let total = header(CONTENT_LENGTH)
                    .and_then(|it| it.trim().parse::<u64>().ok())
                    .and_then(|it| it.checked_add(downloaded))
                    .filter(|it| *it > 0 && *it <= limit);
                if total.is_some() {
                    progress(downloaded, total);
                }
                let mut file = tokio::fs::OpenOptions::from({
                    let mut options = std::fs::OpenOptions::new();
                    options.mode(0o600);
                    options
                })
                .create(true)
                .write(true)
                .append(resumed)
                .truncate(!resumed)
                .open(to)
                .await?;
                let mut body = response.into_body();
                let ended = loop {
                    let frame = match heard(clock, body.frame()).await {
                        Ok(Some(frame)) => frame,
                        Ok(None) => break Ok(()),
                        Err(silent) => break Err(silent),
                    };
                    let data = match frame {
                        Ok(frame) => frame.into_data().unwrap_or_default(),
                        Err(error) => break Err(Failed::Interrupted(error.to_string())),
                    };
                    downloaded += data.len() as u64;
                    if downloaded > limit {
                        break Err(Failed::TooLarge);
                    }
                    file.write_all(&data).await?;
                    let now = clock.now_millis();
                    if now - told_at >= PROGRESS_MS {
                        told_at = now;
                        progress(downloaded, total);
                    }
                };
                file.flush().await?;
                ended
            };
            match attempt.await {
                Ok(()) => return Ok(()),
                Err(Failed::Interrupted(cause)) => {
                    stalled = if downloaded > before { 0 } else { stalled + 1 };
                    let unbegun = downloaded == 0 && !self.retries_unbegun;
                    if unbegun || stalled > STALLED_RETRIES {
                        return Err(Failed::Interrupted(cause));
                    }
                    clock
                        .sleep(Duration::from_secs(2_u64.pow(stalled) - 1))
                        .await;
                }
                Err(other) => return Err(other),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use talia_prims::ManualClock;
    use tokio::io::AsyncReadExt as _;
    use tokio::net::TcpListener;

    use super::*;

    /// A connection that is kept open and says nothing is given up.
    #[tokio::test]
    async fn a_silent_server_does_not_hold_a_download() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let mut kept = Vec::new();
            while let Ok((mut client, _)) = listener.accept().await {
                let _ = client.read(&mut [0; 1024]).await;
                kept.push(client);
            }
        });
        let temporary = tempfile::tempdir().unwrap();
        let to = temporary.path().join("download");
        let clock = ManualClock::default();
        let timed = clock.clone();
        let download = tokio::spawn(async move {
            let http = Http::new(true).unwrap();
            http.to_file(&url, &to, 1024, &timed, &|_, _| {}).await
        });
        while !download.is_finished() {
            clock.advance(SILENT).await;
        }
        let failed = download.await.unwrap().unwrap_err();
        assert!(matches!(failed, Failed::Interrupted(_)), "{failed}");
    }
}
