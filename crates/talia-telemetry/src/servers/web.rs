//! The addresses a project names as its pages: which of them answer with a page
//! (`preview/PortScanner.ts`). Only those are ever requested: owning a process
//! says nothing about its protocol, and HTTP bytes break binary ones.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use http_body_util::Empty;
use hyper::body::Bytes;
use hyper::header::{ACCEPT, CONTENT_TYPE, LOCATION};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use talia_contracts::TrimmedNonEmptyString;
use talia_contracts_rpc::DiscoveredLocalServer;
use talia_prims::{Clock, timeout};
use url::Url;

use super::listeners::is_owned;

const MAX_URLS: usize = 32;
const MAX_URL_LENGTH: usize = 2_048;
const TIMEOUT: Duration = Duration::from_secs(1);
const CACHE_TTL: i64 = 15_000;
const CONCURRENCY: usize = 16;

fn is_loopback(host: &str) -> bool {
    matches!(
        host,
        "localhost" | "127.0.0.1" | "0.0.0.0" | "::1" | "[::1]"
    )
}

fn server_key(host: &str, port: u64) -> String {
    let host = if is_loopback(host) {
        "loopback".to_owned()
    } else {
        host.to_lowercase()
    };
    format!("{host}:{port}")
}

fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// `normalizeConfiguredUrls`: the loopback web addresses among the first 32.
pub fn normalize<'a>(urls: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut seen = HashSet::new();
    urls.into_iter()
        .take(MAX_URLS)
        .filter(|raw| length(raw) <= MAX_URL_LENGTH)
        .filter_map(|raw| {
            let mut url = Url::parse(raw).ok()?;
            if !matches!(url.scheme(), "http" | "https") || !url.host_str().is_some_and(is_loopback)
            {
                return None;
            }
            if length(url.as_str()) > MAX_URL_LENGTH {
                return None;
            }
            if url.host_str() == Some("0.0.0.0") {
                url.set_host(Some("localhost")).ok()?;
            }
            let url = String::from(url);
            (length(&url) <= MAX_URL_LENGTH && seen.insert(url.clone())).then_some(url)
        })
        .collect()
}

/// The host and port a normalized address points at.
fn target(raw: &str) -> Option<(String, u64)> {
    let url = Url::parse(raw).ok()?;
    let port = url.port_or_known_default()?;
    Some((url.host_str()?.to_owned(), u64::from(port)))
}

fn cache_key(raw: &str) -> String {
    match Url::parse(raw) {
        Ok(mut url) => {
            url.set_fragment(None);
            url.into()
        }
        Err(_) => raw.to_owned(),
    }
}

/// One scan's answer, before it is cut to what a subscriber asked for.
#[derive(Debug, Default)]
pub struct Snapshot {
    /// The listeners somebody owns.
    pub discovered: Vec<DiscoveredLocalServer>,
    /// The configured addresses that serve a page, by address.
    pub configured: HashMap<String, DiscoveredLocalServer>,
}

/// `projectWebProbeSnapshot`: what one subscriber sees, by port.
pub fn project(snapshot: &Snapshot, urls: &[String]) -> Vec<DiscoveredLocalServer> {
    // In the order they were found, one per server.
    let mut visible: Vec<(String, DiscoveredLocalServer)> = Vec::new();
    let mut first: HashMap<String, &str> = HashMap::new();
    let shown = |visible: &Vec<(String, DiscoveredLocalServer)>, key: &str| {
        visible.iter().any(|(shown, _)| shown == key)
    };
    for raw in urls {
        let Some((host, port)) = target(raw) else {
            continue;
        };
        let key = server_key(&host, port);
        first.entry(key.clone()).or_insert(raw);
        if shown(&visible, &key) {
            continue;
        }
        if let Some(found) = snapshot.configured.get(&cache_key(raw))
            && let Ok(url) = TrimmedNonEmptyString::new(raw.as_str())
        {
            let mut found = found.clone();
            found.url = url;
            visible.push((key, found));
        }
    }
    // An owned listener whose configured check failed still opens at this
    // caller's address.
    for server in &snapshot.discovered {
        let key = server_key(server.host.as_str(), server.port);
        if shown(&visible, &key) {
            continue;
        }
        let mut server = server.clone();
        if let Some(url) = first.get(&key)
            && let Ok(url) = TrimmedNonEmptyString::new(*url)
        {
            server.url = url;
        }
        visible.push((key, server));
    }
    let mut servers: Vec<DiscoveredLocalServer> =
        visible.into_iter().map(|(_, server)| server).collect();
    servers.sort_by_key(|server| server.port);
    servers
}

type Pool = Client<HttpsConnector<HttpConnector>, Empty<Bytes>>;

/// Asks configured addresses whether they serve a page.
#[derive(Debug, Default)]
pub struct Prober {
    client: Option<Pool>,
    /// By address: who listened then, the answer, and until when it holds.
    cache: HashMap<String, (Option<u64>, bool, i64)>,
}

#[allow(
    deprecated,
    reason = "ring: aws-lc-rs is a C library that takes minutes to build"
)]
fn client() -> Option<Pool> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let connector = HttpsConnectorBuilder::new()
        .with_provider_and_native_roots(provider)
        .map_err(|error| tracing::warn!(%error, "no TLS for the preview probes"))
        .ok()?
        .https_or_http()
        .enable_http1()
        .build();
    Some(Client::builder(TokioExecutor::new()).build(connector))
}

/// A redirect to somewhere, or a success that is a page.
async fn is_page(client: Pool, url: String) -> bool {
    let request = hyper::Request::get(&url)
        .header(ACCEPT, "*/*")
        .body(Empty::new());
    let Ok(request) = request else {
        return false;
    };
    let Ok(response) = client.request(request).await else {
        return false;
    };
    let status = response.status().as_u16();
    let header = |name| {
        let value = response.headers().get(name)?;
        Some(value.to_str().ok()?.trim())
    };
    if matches!(status, 301 | 302 | 303 | 307 | 308)
        && header(LOCATION).is_some_and(|to| !to.is_empty())
    {
        return true;
    }
    if !(200..300).contains(&status) || matches!(status, 204 | 205) {
        return false;
    }
    let kind = header(CONTENT_TYPE).and_then(|kind| kind.split(';').next());
    kind.is_some_and(|kind| {
        let kind = kind.trim();
        kind.eq_ignore_ascii_case("text/html") || kind.eq_ignore_ascii_case("application/xhtml+xml")
    })
}

impl Prober {
    /// `probeWebServers`: of these listeners and addresses, what a scan found.
    pub async fn snapshot(
        &mut self,
        listeners: Vec<DiscoveredLocalServer>,
        urls: &[String],
        clock: &Arc<dyn Clock>,
    ) -> Snapshot {
        let by_key: HashMap<String, &DiscoveredLocalServer> = listeners
            .iter()
            .map(|server| (server_key(server.host.as_str(), server.port), server))
            .collect();
        // One group per address without its fragment.
        let mut groups: BTreeMap<String, (String, DiscoveredLocalServer)> = BTreeMap::new();
        for raw in urls {
            let Some((host, port)) = target(raw) else {
                continue;
            };
            let listening = by_key.get(&server_key(&host, port));
            let server = listening.map(|&server| server.clone()).or_else(|| {
                Some(DiscoveredLocalServer {
                    host: TrimmedNonEmptyString::new(host).ok()?,
                    port,
                    url: TrimmedNonEmptyString::new(raw.as_str()).ok()?,
                    process_name: None,
                    pid: None,
                    terminal: None,
                    agent: None,
                })
            });
            if let Some(server) = server {
                groups
                    .entry(cache_key(raw))
                    .or_insert_with(|| (raw.clone(), server));
            }
        }

        let now = clock.now_millis();
        if !groups.is_empty() && self.client.is_none() {
            self.client = client();
        }
        let mut answers: HashMap<String, bool> = HashMap::new();
        let mut asking = Vec::new();
        for (key, (url, server)) in &groups {
            match self.cache.get(key) {
                Some(&(pid, web, until)) if pid == server.pid && until > now => {
                    answers.insert(key.clone(), web);
                }
                _ => asking.push((key.clone(), url.clone(), server.pid)),
            }
        }
        let mut asked = Vec::new();
        for chunk in asking.chunks(CONCURRENCY) {
            let mut set = tokio::task::JoinSet::new();
            for (key, url, pid) in chunk.iter().cloned() {
                let (client, clock) = (self.client.clone(), Arc::clone(clock));
                set.spawn(async move {
                    let web = match client {
                        Some(client) => timeout(&*clock, TIMEOUT, is_page(client, url))
                            .await
                            .unwrap_or(false),
                        None => false,
                    };
                    (key, pid, web)
                });
            }
            asked.extend(set.join_all().await);
        }
        let done = clock.now_millis();
        self.cache.retain(|_, &mut (_, _, until)| until > done);
        for (key, pid, web) in asked {
            self.cache.insert(key.clone(), (pid, web, done + CACHE_TTL));
            answers.insert(key, web);
        }

        let mut configured = HashMap::new();
        for (key, (url, mut server)) in groups {
            if answers.get(&key) == Some(&true)
                && let Ok(url) = TrimmedNonEmptyString::new(url)
            {
                server.url = url;
                configured.insert(key, server);
            }
        }
        Snapshot {
            discovered: listeners.into_iter().filter(is_owned).collect(),
            configured,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_loopback_web_addresses_are_kept() {
        let urls = [
            "http://localhost:3000/a",
            "https://0.0.0.0:3443/",
            "http://[::1]:5000",
            "http://127.1:80",
            "http://example.com:3000",
            "ftp://localhost/",
            "nonsense",
            "http://localhost:3000/a",
        ];
        assert_eq!(
            normalize(urls),
            [
                "http://localhost:3000/a",
                "https://localhost:3443/",
                "http://[::1]:5000/",
                "http://127.0.0.1/",
            ]
        );
    }
}
