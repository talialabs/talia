//! Pictures and videos of GitHub that it gives only to a request with a login
//! (`packages/source-control-github/src/server/gitHubMediaFetch.ts` and
//! `shared/gitHubMedia.ts`). GitLab's uploads are in [`gitlab`].
//!
//! GitHub's token goes to GitHub's own media hosts over https and to nothing else:
//! redirects are followed here, one request each, and every one is asked anew
//! whether it gets the token. What a redirect leads to authorizes with its own
//! signature.

mod gitlab;
mod glab;

use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt as _;
use futures_util::stream::BoxStream;
use http_body_util::BodyExt as _;
use hyper::Method;
use hyper::header::{
    ACCEPT, ACCEPT_ENCODING, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue,
    LOCATION, USER_AGENT,
};
use regex::Regex;
use serde_json::{Value, json};
use talia_contracts::ServerSettings;
use talia_kernel::{Cause, HostMediaAnswer, HostMediaRequest, HostMediaUrl, cause};
use talia_prims::{Clock, timeout};
use url::Url;

use crate::github::Transport;
use crate::github::{Context, GitHub, RestRequest};

const WEB_HOSTS: [&str; 2] = ["github.com", "www.github.com"];
const RAW_HOST: &str = "raw.githubusercontent.com";
const LFS_HOST: &str = "media.githubusercontent.com";
const SIGNED_HOST: &str = "private-user-images.githubusercontent.com";
const MAX_REDIRECTS: usize = 3;
/// GitHub's signed upload links last about five minutes.
const SIGNED_TTL_MILLIS: i64 = 4 * 60_000;
const SIGNED_ENTRIES: usize = 64;
/// How long a host has to begin its answer, and how long it may then send
/// nothing (`undici`'s `headersTimeout` and `bodyTimeout`). The whole of a film
/// has no limit.
const SILENCE_LIMIT: Duration = Duration::from_secs(300);

fn pattern(text: &str) -> Regex {
    // The patterns are constants, and the tests run each of them.
    Regex::new(text).expect("a valid pattern")
}

static ATTACHMENT: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^/user-attachments/assets/[0-9A-Za-z_-]+$"));
static LEGACY_ATTACHMENT: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^/([^/]+/[^/]+)/assets/[0-9]+/[0-9A-Za-z_-]+$"));
/// `blob` and `raw` both address file bytes; `raw` is the one the token is
/// honoured on.
static REPOSITORY_FILE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^/([^/]+)/([^/]+)/(?:raw|blob)/(.*[^/])$"));
static REPOSITORY: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^[0-9A-Za-z_.-]+/[0-9A-Za-z_.-]+$"));

fn host(url: &Url) -> String {
    url.host_str().unwrap_or_default().to_ascii_lowercase()
}

fn media(fetch_url: String, immutable: bool) -> Option<HostMediaUrl> {
    let parsed = Url::parse(&fetch_url).ok()?;
    let segment = parsed.path().rsplit('/').next().unwrap_or_default();
    let decoded = percent_decoded(segment).unwrap_or_else(|| segment.to_owned());
    let name: String = decoded
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\\' | '/'))
        .collect();
    Some(HostMediaUrl {
        fetch_url,
        file_name: match name.is_empty() {
            true => "github-media".to_owned(),
            false => name,
        },
        immutable,
    })
}

/// `decodeURIComponent`; `None` where it would throw.
fn percent_decoded(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        if byte != b'%' {
            bytes.push(byte);
            continue;
        }
        let digit = |byte: Option<u8>| char::from(byte?).to_digit(16);
        let high = digit(rest.next())?;
        let low = digit(rest.next())?;
        bytes.push(u8::try_from(high * 16 + low).ok()?);
    }
    String::from_utf8(bytes).ok()
}

fn path_and_query(url: &Url) -> String {
    match url.query().filter(|query| !query.is_empty()) {
        Some(query) => format!("{}?{query}", url.path()),
        None => url.path().to_owned(),
    }
}

/// A branch or tag can move; a raw file is fixed only when read at a full
/// commit id.
fn raw_file(fetch_url: String) -> Option<HostMediaUrl> {
    let parsed = Url::parse(&fetch_url).ok()?;
    let reference = parsed.path().split('/').nth(3).unwrap_or_default();
    let commit = reference.len() == 40
        && reference
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    media(fetch_url, commit)
}

/// What of `url` this server fetches under `settings`: nothing of a host that
/// is switched off.
pub(crate) fn claimed(settings: &ServerSettings, url: &str) -> Option<HostMediaUrl> {
    let on = |kind: &str| {
        let host = serde_json::to_value(settings.source_control_hosts.get(kind));
        !host.is_ok_and(|host| host["enabled"] == Value::Bool(false))
    };
    // GitHub's addresses first: a file of a repository can lie under a folder
    // that is named as GitLab's uploads are.
    match media_url(url) {
        Some(media) => Some(media).filter(|_| on("github")),
        None => gitlab::media_url(url).filter(|_| on("gitlab")),
    }
}

/// `gitHubMediaUrl`: the one address of the file `url` names, when GitHub may
/// ask a login for it.
pub(crate) fn media_url(url: &str) -> Option<HostMediaUrl> {
    let url = Url::parse(url).ok()?;
    if url.scheme() != "https" {
        return None;
    }
    let host = host(&url);
    if host == RAW_HOST {
        return raw_file(format!("https://{host}{}", path_and_query(&url)));
    }
    if host == LFS_HOST {
        return media(format!("https://{host}{}", path_and_query(&url)), false);
    }
    if !WEB_HOSTS.contains(&host.as_str()) {
        return None;
    }
    let path = url.path();
    if ATTACHMENT.is_match(path) || LEGACY_ATTACHMENT.is_match(path) {
        return media(format!("https://github.com{path}"), true);
    }
    let file = REPOSITORY_FILE.captures(path)?;
    raw_file(format!(
        "https://{RAW_HOST}/{}/{}/{}",
        &file[1], &file[2], &file[3]
    ))
}

/// Where GitHub serves the object of a file that Git LFS tracks; a raw read of
/// one returns its pointer.
fn lfs_url(raw: &str) -> Option<String> {
    let url = Url::parse(raw).ok()?;
    (url.scheme() == "https" && host(&url) == RAW_HOST)
        .then(|| format!("https://{LFS_HOST}/media{}", path_and_query(&url)))
}

/// Whether a request to `url` may carry the token.
fn credentialed(url: &Url) -> bool {
    let host = host(url);
    url.scheme() == "https"
        && url.port().is_none()
        && (WEB_HOSTS.contains(&host.as_str()) || host == RAW_HOST || host == LFS_HOST)
}

/// GitHub's `Authorization` for a target: the token where it may go.
fn carried(token: Option<&str>) -> impl Fn(&Url) -> Option<String> + Send {
    move |target| {
        let token = token.filter(|_| credentialed(target))?;
        Some(format!("Bearer {token}"))
    }
}

/// The repository an upload has to be rendered in; `None` when `url` is not an
/// upload.
fn upload_repository(url: &str, asked: Option<&str>) -> Option<String> {
    let url = Url::parse(url).ok()?;
    let plain = url.scheme() == "https"
        && url.host_str() == Some("github.com")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none();
    let legacy = LEGACY_ATTACHMENT.captures(url.path());
    if !plain || !(ATTACHMENT.is_match(url.path()) || legacy.is_some()) {
        return None;
    }
    // A legacy upload names its repository; one the caller supplies cannot
    // override that.
    let repository = legacy.map_or_else(
        || asked.map(str::to_owned),
        |found| Some(found[1].to_owned()),
    )?;
    REPOSITORY.is_match(&repository).then_some(repository)
}

/// One request, redirects not followed.
#[async_trait]
pub(crate) trait Hop: Send + Sync {
    async fn get(&self, url: &Url, headers: HeaderMap) -> Result<HostMediaAnswer, Cause>;
}

/// A token and what names it in a cache key.
#[derive(Clone)]
pub(crate) struct Login {
    pub token: String,
    pub fingerprint: String,
}

/// The login Settings and `gh` hold for github.com.
#[async_trait]
pub(crate) trait Account: Send + Sync {
    async fn login(&self, repository: Option<&str>) -> Option<Login>;
    /// The markdown `text` as HTML, rendered in `repository`.
    async fn render(&self, text: &str, repository: &str) -> Option<String>;
}

struct Signed {
    key: String,
    at: i64,
    url: String,
}

pub(crate) struct Fetcher {
    pub hop: Arc<dyn Hop>,
    pub account: Arc<dyn Account>,
    pub clock: Arc<dyn Clock>,
    /// The signed links of uploads that needed rendering, the oldest first.
    signed: Mutex<Vec<Signed>>,
    /// The logins that read GitLab's uploads.
    uploads: Option<Arc<dyn gitlab::Logins>>,
}

fn content_type(answer: &HostMediaAnswer) -> String {
    let value = answer.headers.get(CONTENT_TYPE.as_str());
    let kind = value.and_then(|value| value.split(';').next());
    kind.unwrap_or_default().trim().to_ascii_lowercase()
}

fn is_media(kind: &str) -> bool {
    static MEDIA: LazyLock<Regex> =
        LazyLock::new(|| pattern(r"^(?i)(?:image|video|audio)/[0-9A-Za-z_!#$&^.+-]+$"));
    MEDIA.is_match(kind)
}

fn complete(answer: &HostMediaAnswer) -> bool {
    matches!(answer.status, 200 | 206)
}

impl Fetcher {
    pub(crate) fn new(hop: Arc<dyn Hop>, account: Arc<dyn Account>, clock: Arc<dyn Clock>) -> Self {
        Self {
            hop,
            account,
            clock,
            signed: Mutex::default(),
            uploads: None,
        }
    }

    /// Reads GitLab's uploads too, with these logins.
    pub(crate) fn with_gitlab(mut self, logins: Arc<dyn gitlab::Logins>) -> Self {
        self.uploads = Some(logins);
        self
    }

    /// Asks for `url`, following redirects; `None` for a redirect that leads
    /// nowhere it may go. `authorization` says of each address what its request
    /// carries.
    async fn follow(
        &self,
        url: &str,
        forwarded: &[(String, String)],
        authorization: impl Fn(&Url) -> Option<String> + Send,
    ) -> Result<Option<HostMediaAnswer>, Cause> {
        let Ok(mut target) = Url::parse(url) else {
            return Ok(None);
        };
        for hop in 0.. {
            let mut headers = HeaderMap::new();
            for (name, value) in forwarded {
                if let (Ok(name), Ok(value)) = (
                    HeaderName::try_from(name.as_str()),
                    HeaderValue::try_from(value.as_str()),
                ) {
                    headers.insert(name, value);
                }
            }
            // The bytes are streamed straight through, so no encoding.
            headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
            headers.remove(AUTHORIZATION);
            if let Some(authorization) = authorization(&target)
                && let Ok(mut value) = HeaderValue::try_from(authorization)
            {
                value.set_sensitive(true);
                headers.insert(AUTHORIZATION, value);
            }
            let asked = self.hop.get(&target, headers);
            let answer = timeout(self.clock.as_ref(), SILENCE_LIMIT, asked).await;
            let answer = answer.ok_or_else(|| cause("Could not fetch media: no answer"))??;
            if answer.status == 304 || !(300..400).contains(&answer.status) {
                return Ok(Some(HostMediaAnswer {
                    body: ended_when_silent(answer.body, self.clock.clone()),
                    ..answer
                }));
            }
            let location = answer.headers.get(LOCATION.as_str());
            let Some(location) = location.filter(|_| hop < MAX_REDIRECTS) else {
                return Ok(None);
            };
            let Ok(next) = target.join(location) else {
                return Ok(None);
            };
            if next.scheme() != "https" || !next.username().is_empty() || next.password().is_some()
            {
                return Ok(None);
            }
            target = next;
        }
        Ok(None)
    }

    fn remembered(&self) -> std::sync::MutexGuard<'_, Vec<Signed>> {
        self.signed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// An organization with SAML single sign-on answers a token with its
    /// sign-in page. The link rendered as markdown in the repository comes back
    /// signed.
    async fn render_signed(&self, url: &str, repository: &str) -> Option<String> {
        static IMAGE: LazyLock<Regex> =
            LazyLock::new(|| pattern(r#"(?i)<img\b[^>]*\ssrc\s*=\s*(?:"([^"\n]*)"|'([^'\n]*)')"#));
        let html = self
            .account
            .render(&format!("![]({url})"), repository)
            .await?;
        IMAGE.captures_iter(&html).find_map(|found| {
            let source = found.get(1).or_else(|| found.get(2))?.as_str();
            let signed = Url::parse(&source.replace("&amp;", "&")).ok()?;
            let jwt = signed.query_pairs().find(|(name, _)| name == "jwt");
            let usable = signed.scheme() == "https"
                && signed.host_str() == Some(SIGNED_HOST)
                && signed.port().is_none()
                && signed.username().is_empty()
                && signed.password().is_none()
                && jwt.is_some_and(|(_, value)| !value.is_empty());
            usable.then(|| signed.into())
        })
    }

    pub(crate) async fn fetch(
        &self,
        request: &HostMediaRequest,
    ) -> Result<Option<HostMediaAnswer>, Cause> {
        if let Some(logins) = &self.uploads
            && media_url(&request.url).is_none()
            && gitlab::media_url(&request.url).is_some()
        {
            return self.fetch_upload(logins.as_ref(), request).await;
        }
        let asked = request.repository.as_deref();
        let upload = upload_repository(&request.url, asked);
        let account = upload.clone().or_else(|| asked.map(str::to_owned));
        let account = account.filter(|name| REPOSITORY.is_match(name));
        let login = self.account.login(account.as_deref()).await;
        let repository = upload.filter(|_| login.is_some());
        let key = login
            .as_ref()
            .zip(repository.as_ref())
            .map(|(login, name)| format!("{}|{name}|{}", login.fingerprint, request.url));
        let now = self.clock.now_millis();
        let cached = key.as_ref().and_then(|key| {
            let signed = self.remembered();
            let found = signed.iter().find(|entry| entry.key == *key)?;
            (now - found.at < SIGNED_TTL_MILLIS).then(|| found.url.clone())
        });
        let forget = |key: &str| self.remembered().retain(|entry| entry.key != key);
        let token = login.as_ref().map(|login| login.token.as_str());
        let response = match (&key, cached) {
            (Some(key), Some(url)) => {
                let response = self.follow(&url, &request.headers, |_| None).await?;
                if response.as_ref().is_none_or(|answer| answer.status >= 400) {
                    forget(key);
                }
                // A signed URL can expire before its time; only then is a fresh
                // one worth rendering.
                if response.as_ref().is_none_or(|answer| answer.status != 403) {
                    return Ok(response);
                }
                response
            }
            _ => {
                if let Some(key) = &key {
                    forget(key);
                }
                let response = self
                    .follow(&request.url, &request.headers, carried(token))
                    .await?;
                if let Some(lfs) = lfs_url(&request.url)
                    && response
                        .as_ref()
                        .is_some_and(|answer| content_type(answer) == "text/plain")
                {
                    let lfs = self.follow(&lfs, &request.headers, carried(token)).await?;
                    if let Some(lfs) = lfs
                        && (lfs.status == 304 || complete(&lfs) && is_media(&content_type(&lfs)))
                    {
                        return Ok(Some(lfs));
                    }
                }
                if response
                    .as_ref()
                    .is_none_or(|answer| content_type(answer) != "text/html")
                {
                    return Ok(response);
                }
                response
            }
        };
        let (Some(key), Some(repository), Some(login)) = (key, repository, login) else {
            return Ok(response);
        };
        let Some(signed) = self.render_signed(&request.url, &repository).await else {
            return Ok(response);
        };
        let media = self.follow(&signed, &request.headers, |_| None).await?;
        if let Some(media) = &media
            && complete(media)
            && is_media(&content_type(media))
        {
            // The render can run under another account if the user switched
            // meanwhile.
            let current = self.account.login(account.as_deref()).await;
            if current.is_some_and(|current| current.fingerprint == login.fingerprint) {
                let mut remembered = self.remembered();
                if remembered.len() >= SIGNED_ENTRIES {
                    remembered.remove(0);
                }
                remembered.push(Signed {
                    key,
                    at: now,
                    url: signed,
                });
            }
        }
        Ok(media)
    }
}

/// The bytes as they arrive, ended with an error once the host has sent nothing
/// for `SILENCE_LIMIT`. Time in which nobody asks for more does not count.
fn ended_when_silent(
    body: BoxStream<'static, io::Result<Vec<u8>>>,
    clock: Arc<dyn Clock>,
) -> BoxStream<'static, io::Result<Vec<u8>>> {
    futures_util::stream::unfold(Some((body, clock)), |state| async move {
        let (mut body, clock) = state?;
        match timeout(clock.as_ref(), SILENCE_LIMIT, body.next()).await {
            Some(chunk) => {
                let chunk = chunk?;
                let goes_on = chunk.is_ok();
                Some((chunk, goes_on.then_some((body, clock))))
            }
            None => Some((Err(io::ErrorKind::TimedOut.into()), None)),
        }
    })
    .boxed()
}

/// The requests themselves.
struct Https(Transport);

#[async_trait]
impl Hop for Https {
    async fn get(&self, url: &Url, mut headers: HeaderMap) -> Result<HostMediaAnswer, Cause> {
        // What `fetch` says by itself. GitHub's API refuses a request that does
        // not say who asks.
        headers.insert(USER_AGENT, HeaderValue::from_static("talia"));
        headers.insert(ACCEPT, HeaderValue::from_static("*/*"));
        let response = self
            .0
            .open(url, headers)
            .await
            .map_err(|error| cause(format!("Could not fetch media: {error}")))?;
        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .filter_map(|(name, value)| Some((name.to_string(), value.to_str().ok()?.to_owned())))
            .collect();
        let body = response.into_body().into_data_stream();
        let body = body.map(|chunk| chunk.map(Into::into).map_err(io::Error::other));
        Ok(HostMediaAnswer {
            status,
            headers,
            body: body.boxed(),
        })
    }
}

struct FromGitHub(GitHub);

#[async_trait]
impl Account for FromGitHub {
    async fn login(&self, repository: Option<&str>) -> Option<Login> {
        // The login `gh` or Settings hold, never the app's sign-in.
        let credential = self.0.own_credential("github.com", repository).await;
        credential.ok().map(|credential| Login {
            token: credential.token().to_owned(),
            fingerprint: credential.fingerprint.clone(),
        })
    }

    async fn render(&self, text: &str, repository: &str) -> Option<String> {
        let context = Context {
            repository: Some(repository),
            ..Context::new("github.com", "renderMarkdown")
        };
        let request = RestRequest {
            body: Some(json!({ "text": text, "mode": "gfm", "context": repository })),
            accept: Some("text/html"),
            ..RestRequest::new(Method::POST, "markdown")
        };
        let answer = self.0.rest(&context, request).await.ok()?;
        (answer.status == 200 && !answer.truncated).then_some(answer.body)
    }
}

/// The fetcher of a running server. `glab` runs with `env`, in `cwd`.
pub(crate) fn of(
    github: GitHub,
    env: HashMap<String, String>,
    cwd: PathBuf,
    clock: Arc<dyn Clock>,
) -> Fetcher {
    let hop = Arc::new(Https(Transport::default()));
    let logins = glab::Tokens::new(env, cwd, Arc::clone(&clock));
    Fetcher::new(hop, Arc::new(FromGitHub(github)), clock).with_gitlab(Arc::new(logins))
}

#[cfg(test)]
#[path = "media_tests.rs"]
mod tests;
