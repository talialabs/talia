//! The icon a user's MCP server shows in Settings → Tools
//! (`McpServerIcons.ts`), as a data URL small enough to send along: what a
//! server talia is signed in to advertises in `initialize`, or else its site's
//! favicon. Requests go only to an address a sign-in could go to. The configured
//! headers and the token go to the server's own origin and nowhere else.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use http_body_util::{BodyExt as _, Full};
use hyper::body::{Bytes, Incoming};
use hyper::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue, LOCATION};
use hyper::{Method, Request, Response};
use serde_json::{Value, json};
use talia_prims::{Clock, timeout};
use url::{Host, Url};

use crate::outbound::{self, Outbound};

const MAX_ICON_BYTES: usize = 24 * 1024;
const MAX_REDIRECTS: usize = 2;
const LOOKUP_WAIT: Duration = Duration::from_secs(4);
const FOUND_FOR_MS: i64 = 6 * 60 * 60_000;
const MISSING_FOR_MS: i64 = 10 * 60_000;
/// What upstream's client asks `initialize` for.
const PROTOCOL: &str = "2025-11-25";
const SESSION: HeaderName = HeaderName::from_static("mcp-session-id");
const MAX_ANSWER_BYTES: usize = 1024 * 1024;

/// What was found at an address, and when.
#[derive(Default)]
pub(crate) struct Icons(Mutex<HashMap<String, (i64, Option<String>)>>);

impl Icons {
    /// `iconFor`: `None` when the server at `address` shows none. `signed_in`
    /// are the headers of an MCP request to it, the token included.
    pub(crate) async fn of(
        &self,
        address: &str,
        signed_in: Option<HeaderMap>,
        outbound: &Outbound,
        clock: &Arc<dyn Clock>,
    ) -> Option<String> {
        let now = clock.now_millis();
        // Signed in or not finds a different icon, so each is kept on its own.
        let who = match signed_in {
            Some(_) => "signed-in",
            None => "public",
        };
        let key = format!("{who}\n{address}");
        let kept = self.0.lock().ok()?.get(&key).cloned();
        if let Some((at, icon)) = kept {
            let keep_for = match icon {
                Some(_) => FOUND_FOR_MS,
                None => MISSING_FOR_MS,
            };
            if now - at < keep_for {
                return icon;
            }
        }
        let destination = outbound::destination(address)?;
        let look_up = async {
            if let Some(headers) = &signed_in
                && let Some(icon) = advertised(outbound, clock, &destination, headers).await
            {
                return Some(icon);
            }
            let none = HeaderMap::new();
            for candidate in favicons(&destination) {
                if let Some(icon) = image(outbound, clock, candidate, &none).await {
                    return Some(icon);
                }
            }
            None
        };
        let icon = timeout(&**clock, LOOKUP_WAIT, look_up).await.flatten();
        let mut kept = self.0.lock().ok()?;
        kept.insert(key, (now, icon.clone()));
        icon
    }
}

/// `faviconCandidates`: the server's own, then its site's, when the public
/// suffix list knows what that is.
fn favicons(server: &Url) -> Vec<Url> {
    let port = server.port().map(|port| format!(":{port}"));
    let at = |host: &str, port: &str| {
        Url::parse(&format!("{}://{host}{port}/favicon.ico", server.scheme())).ok()
    };
    let own = (server.host_str()).and_then(|host| at(host, port.as_deref().unwrap_or_default()));
    let site = match server.host() {
        Some(Host::Domain(name)) => psl::domain(name.as_bytes())
            .filter(|domain| domain.suffix().is_known())
            .and_then(|domain| str::from_utf8(domain.as_bytes()).ok())
            .and_then(|domain| at(domain, "")),
        _ => None,
    };
    let site = site.filter(|site| Some(site) != own.as_ref());
    own.into_iter().chain(site).collect()
}

/// The icon the server advertises first, when it may be fetched: inline, or at
/// an address of its own origin. One elsewhere could name a private address
/// behind a public host (`advertisedImage`).
async fn advertised(
    outbound: &Outbound,
    clock: &Arc<dyn Clock>,
    server: &Url,
    headers: &HeaderMap,
) -> Option<String> {
    let source = first_icon(outbound, clock, server, headers).await?;
    if source.starts_with("data:image/") {
        return (source.len() <= MAX_ICON_BYTES * 4 / 3 + 64).then_some(source);
    }
    let address = server.join(&source).ok()?;
    if address.origin() != server.origin() {
        return None;
    }
    image(outbound, clock, address, headers).await
}

/// `serverInfo.icons[0].src`, from a session that ends as soon as it is read.
async fn first_icon(
    outbound: &Outbound,
    clock: &Arc<dyn Clock>,
    server: &Url,
    headers: &HeaderMap,
) -> Option<String> {
    let mut headers = headers.clone();
    let accept = HeaderValue::from_static("application/json, text/event-stream");
    headers.insert(ACCEPT, accept);
    let version = HeaderName::from_static("mcp-protocol-version");
    headers.insert(version, HeaderValue::from_static(PROTOCOL));
    let send = |method: Method, headers: &HeaderMap, body: Option<Value>| {
        let mut request = Request::new(Full::default());
        *request.method_mut() = method;
        *request.uri_mut() = server.as_str().parse().unwrap_or_default();
        *request.headers_mut() = headers.clone();
        if let Some(body) = body {
            let kind = HeaderValue::from_static("application/json");
            request.headers_mut().insert(CONTENT_TYPE, kind);
            *request.body_mut() = Full::new(Bytes::from(talia_json::stringify(&body)));
        }
        outbound.send(request, clock)
    };
    let initialize = json!({
        "jsonrpc": "2.0", "id": 0, "method": "initialize",
        "params": {
            "protocolVersion": PROTOCOL, "capabilities": {},
            "clientInfo": { "name": "t3-code", "version": "1.0.0" },
        },
    });
    let response = send(Method::POST, &headers, Some(initialize)).await?;
    if !response.status().is_success() {
        return None;
    }
    let session = response.headers().get(SESSION).cloned();
    if let Some(session) = &session {
        headers.insert(SESSION, session.clone());
    }
    let server_info = answer(response).await.and_then(|mut message| {
        let result = message.get_mut("result")?;
        (result["protocolVersion"] == PROTOCOL && result["capabilities"].is_object())
            .then(|| result["serverInfo"].take())
    });
    let server_info =
        server_info.filter(|info| info["name"].is_string() && info["version"].is_string());
    let mut icon = None;
    if let Some(info) = server_info {
        let initialized = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        let told = send(Method::POST, &headers, Some(initialized)).await;
        if told.is_some_and(|response| response.status().is_success()) {
            icon = info["icons"][0]["src"].as_str().map(str::to_owned);
        }
    }
    if session.is_some() {
        send(Method::DELETE, &headers, None).await;
    }
    icon
}

/// The answer to `initialize`, sent as JSON or as an event of a stream.
async fn answer(response: Response<Incoming>) -> Option<Value> {
    let kind = response.headers().get(CONTENT_TYPE)?.to_str().ok()?;
    let kind = (kind.split(';').next().unwrap_or_default())
        .trim()
        .to_lowercase();
    let streamed = match kind.as_str() {
        "application/json" => false,
        "text/event-stream" => true,
        _ => return None,
    };
    let mut body = response.into_body();
    let mut bytes = Vec::new();
    let ours = |message: &Value| message["id"] == 0 && message.get("method").is_none();
    while let Some(frame) = body.frame().await {
        if let Some(data) = frame.ok()?.data_ref() {
            if bytes.len() + data.len() > MAX_ANSWER_BYTES {
                return None;
            }
            bytes.extend_from_slice(data);
        }
        if streamed && let Some(message) = events(&bytes).find(|message| ours(message)) {
            return Some(message);
        }
    }
    let message: Value = serde_json::from_slice(&bytes).ok()?;
    (!streamed && ours(&message)).then_some(message)
}

/// The messages of the whole events in what a stream has sent so far.
fn events(sent: &[u8]) -> impl Iterator<Item = Value> {
    let text = String::from_utf8_lossy(sent).replace("\r\n", "\n");
    let mut whole: Vec<&str> = text.split("\n\n").collect();
    // What follows the last blank line is not whole yet.
    whole.pop();
    let messages: Vec<Value> = whole
        .into_iter()
        .filter_map(|event| {
            let lines = event.lines().filter_map(|line| line.strip_prefix("data:"));
            let data: Vec<&str> = lines
                .map(|line| line.strip_prefix(' ').unwrap_or(line))
                .collect();
            serde_json::from_str(&data.join("\n")).ok()
        })
        .collect();
    messages.into_iter()
}

/// The image at `url` as a data URL; anything else, or too large, is none.
/// Redirects are followed within the origin only, and `headers` go along.
async fn image(
    outbound: &Outbound,
    clock: &Arc<dyn Clock>,
    mut url: Url,
    headers: &HeaderMap,
) -> Option<String> {
    for _ in 0..=MAX_REDIRECTS {
        let mut request = Request::new(Full::default());
        *request.uri_mut() = url.as_str().parse().ok()?;
        *request.headers_mut() = headers.clone();
        let response = outbound.send(request, clock).await?;
        let status = response.status();
        let header = |name| response.headers().get(name)?.to_str().ok();
        if status.is_redirection()
            && let Some(location) = header(LOCATION)
        {
            let next = url.join(location).ok()?;
            if next.origin() != url.origin() {
                return None;
            }
            url = next;
            continue;
        }
        let kind = header(CONTENT_TYPE).unwrap_or_default();
        let kind = (kind.split(';').next().unwrap_or_default())
            .trim()
            .to_lowercase();
        let untyped_ico =
            url.path().ends_with(".ico") && (kind.is_empty() || kind == "application/octet-stream");
        if status != 200 || !(kind.starts_with("image/") || untyped_ico) {
            return None;
        }
        let mut body = response.into_body();
        let mut bytes = Vec::new();
        while let Some(frame) = body.frame().await {
            if let Some(data) = frame.ok()?.data_ref() {
                if bytes.len() + data.len() > MAX_ICON_BYTES {
                    return None;
                }
                bytes.extend_from_slice(data);
            }
        }
        let mime = match kind.starts_with("image/") {
            true => kind.as_str(),
            false => "image/x-icon",
        };
        return (!bytes.is_empty())
            .then(|| format!("data:{mime};base64,{}", STANDARD.encode(bytes)));
    }
    None
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::extract::Request as Asked;
    use axum::http::StatusCode;
    use axum::response::IntoResponse as _;
    use talia_prims::ManualClock;

    use super::*;

    type Log = Arc<Mutex<Vec<String>>>;

    /// A signed-in server that says `icons` of itself, as JSON or as an event
    /// of a stream, and notes what it is asked.
    async fn server(icons: Value, streamed: bool) -> (Url, Log) {
        let log = Log::default();
        let noted = Arc::clone(&log);
        let app = Router::new().fallback(move |asked: Asked| {
            let (icons, log) = (icons.clone(), Arc::clone(&noted));
            async move {
                let (parts, body) = asked.into_parts();
                let body = axum::body::to_bytes(body, 4096).await.unwrap();
                let message: Value = serde_json::from_slice(&body).unwrap_or_default();
                let header = |name: &str| {
                    let value = parts.headers.get(name);
                    value.map_or("-", |value| value.to_str().unwrap())
                };
                log.lock().unwrap().push(format!(
                    "{} {} {} {} {}",
                    parts.method,
                    parts.uri.path(),
                    message["method"].as_str().unwrap_or("-"),
                    header("authorization"),
                    header("mcp-session-id"),
                ));
                let image = [(CONTENT_TYPE, "image/png")];
                match (parts.uri.path(), message["method"].as_str()) {
                    ("/favicon.ico", _) => (image, "favicon").into_response(),
                    ("/own.png", _) => (image, "own").into_response(),
                    (_, Some("initialize")) => {
                        let version = &message["params"]["protocolVersion"];
                        let result = json!({
                            "protocolVersion": version, "capabilities": {},
                            "serverInfo": { "name": "n", "version": "1", "icons": icons },
                        });
                        let answer = json!({ "jsonrpc": "2.0", "id": 0, "result": result });
                        let (kind, body) = match streamed {
                            true => ("text/event-stream", format!(": hi\n\ndata: {answer}\n\n")),
                            false => ("application/json", answer.to_string()),
                        };
                        let headers = [(CONTENT_TYPE, kind.to_owned()), (SESSION, "s".to_owned())];
                        (headers, body).into_response()
                    }
                    _ => StatusCode::ACCEPTED.into_response(),
                }
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (Url::parse(&url).unwrap(), log)
    }

    #[tokio::test]
    async fn a_signed_in_server_shows_the_icon_it_advertises() {
        let inline = "data:image/png;base64,aWNvbg==";
        let own = format!("data:image/png;base64,{}", STANDARD.encode("own"));
        let favicon = format!("data:image/png;base64,{}", STANDARD.encode("favicon"));
        let cases = [
            (json!([{ "src": inline }]), false, inline),
            (json!([{ "src": "own.png" }]), true, own.as_str()),
            (
                json!([{ "src": "http://127.0.0.1:1/own.png" }]),
                false,
                favicon.as_str(),
            ),
            (
                json!([{ "src": "data:text/html,no" }]),
                true,
                favicon.as_str(),
            ),
            (json!([]), false, favicon.as_str()),
        ];
        let clock: Arc<dyn Clock> = Arc::new(ManualClock::default());
        for (icons, streamed, shown) in cases {
            let (url, log) = server(icons.clone(), streamed).await;
            let (kept, outbound) = (Icons::default(), Outbound::default());
            let mut headers = HeaderMap::new();
            headers.insert("authorization", HeaderValue::from_static("Bearer t"));
            let icon = kept
                .of(url.as_str(), Some(headers), &outbound, &clock)
                .await;
            assert_eq!(icon.as_deref(), Some(shown), "{icons}");
            let asked = std::mem::take(&mut *log.lock().unwrap());
            let session = [
                "POST /mcp initialize Bearer t -",
                "POST /mcp notifications/initialized Bearer t s",
                "DELETE /mcp - Bearer t s",
            ];
            assert_eq!(asked[..3], session, "{icons}");
            let then = match shown {
                _ if shown == own => vec!["GET /own.png - Bearer t -"],
                _ if shown == favicon => vec!["GET /favicon.ico - - -"],
                _ => vec![],
            };
            assert_eq!(asked[3..], then, "{icons}");
            // Signed out, the favicon is asked for and nothing else.
            let public = kept.of(url.as_str(), None, &outbound, &clock).await;
            assert_eq!(public.as_deref(), Some(favicon.as_str()), "{icons}");
            assert_eq!(*log.lock().unwrap(), ["GET /favicon.ico - - -"]);
        }
    }

    #[test]
    fn a_site_is_asked_after_the_server_itself() {
        let asked = |address: &str| {
            let server = Url::parse(address).unwrap();
            let found = favicons(&server).into_iter().map(String::from);
            found.collect::<Vec<_>>().join(" ")
        };
        assert_eq!(
            asked("https://mcp.eu.example.co.uk:8443/mcp"),
            "https://mcp.eu.example.co.uk:8443/favicon.ico https://example.co.uk/favicon.ico"
        );
        assert_eq!(
            asked("https://example.com/mcp"),
            "https://example.com/favicon.ico"
        );
        // A suffix that is a site of its own for each name under it.
        assert_eq!(
            asked("https://mcp.one.github.io/"),
            "https://mcp.one.github.io/favicon.ico https://one.github.io/favicon.ico"
        );
        for alone in [
            "http://localhost:3000/mcp",
            "http://api.localhost/mcp",
            "http://127.0.0.1:9/mcp",
            "http://[::1]:9/mcp",
            "https://tools.team.nothing-known/mcp",
        ] {
            assert_eq!(asked(alone).split(' ').count(), 1, "{alone}");
        }
    }
}
