//! The icon a user's MCP server shows in Settings → Tools
//! (`McpServerIcons.ts`): its site's favicon, as a data URL small enough to send
//! along. Nothing of the server's configuration goes with the requests, and
//! they are made only to an address a sign-in could go to.
//!
//! Upstream first asks a signed-in server for the icon it advertises. That
//! comes with signing in, which is not built.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use http_body_util::BodyExt as _;
use hyper::header::{CONTENT_TYPE, LOCATION};
use talia_prims::{Clock, timeout};
use url::{Host, Url};

use crate::outbound::{self, Outbound};

const MAX_ICON_BYTES: usize = 24 * 1024;
const MAX_REDIRECTS: usize = 2;
const LOOKUP_WAIT: Duration = Duration::from_secs(4);
const FOUND_FOR_MS: i64 = 6 * 60 * 60_000;
const MISSING_FOR_MS: i64 = 10 * 60_000;

/// What was found at an address, and when.
#[derive(Default)]
pub(crate) struct Icons(Mutex<HashMap<String, (i64, Option<String>)>>);

impl Icons {
    /// `iconFor`: `None` when the server at `address` shows none.
    pub(crate) async fn of(
        &self,
        address: &str,
        outbound: &Outbound,
        clock: &Arc<dyn Clock>,
    ) -> Option<String> {
        let now = clock.now_millis();
        let kept = self.0.lock().ok()?.get(address).cloned();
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
            for candidate in favicons(&destination) {
                if let Some(icon) = image(outbound, clock, candidate).await {
                    return Some(icon);
                }
            }
            None
        };
        let icon = timeout(&**clock, LOOKUP_WAIT, look_up).await.flatten();
        let mut kept = self.0.lock().ok()?;
        kept.insert(address.to_owned(), (now, icon.clone()));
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

/// The image at `url` as a data URL; anything else, or too large, is none.
/// Redirects are followed within the origin only: one elsewhere could name a
/// private address behind a public host.
async fn image(outbound: &Outbound, clock: &Arc<dyn Clock>, mut url: Url) -> Option<String> {
    for _ in 0..=MAX_REDIRECTS {
        let response = outbound.get(&url, clock).await?;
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
    use super::*;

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
