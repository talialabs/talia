//! A web app on a development server of its own (`--dev-url`): browsers on this
//! machine are sent there, and its pages may call this server with their
//! cookie. Upstream: `http.ts`.

use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, header, request::Parts};
use axum::middleware::Next;
use axum::routing::MethodRouter;
use talia_app::DevWeb;
use url::Url;

use crate::reply;
use crate::{MCP_ROUTE, MCP_UPSTREAMS};

/// Pages of the desktop app, which are served from its own scheme.
const DESKTOP_ORIGINS: [&str; 2] = ["t3code://app", "t3code-dev://app"];

/// Paths the development server passes on to this one. A request for one that
/// nothing here answers is not for a page.
const PROXIED: [&str; 5] = ["/api", "/oauth", "/.well-known", "/ws", "/mcp"];

pub(crate) fn proxied(path: &str) -> bool {
    PROXIED.iter().any(|prefix| {
        path.strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

/// Whether the request was made to this machine by a loopback name. Without a
/// `Host` upstream takes `localhost`.
pub(crate) fn on_this_machine(parts: &Parts) -> bool {
    let host = parts.headers.get(header::HOST);
    let Some(host) = host else { return true };
    let url = host.to_str().ok();
    let url = url.and_then(|host| Url::parse(&format!("http://{host}/")).ok());
    url.and_then(|url| url.host_str().map(str::to_owned))
        .is_some_and(|host| matches!(host.as_str(), "127.0.0.1" | "[::1]" | "localhost"))
}

/// The same page on the development server: its address with the request's
/// path and query.
pub(crate) fn redirect(dev: &str, request: &Url) -> Option<String> {
    let mut url = Url::parse(dev).ok()?;
    url.set_path(request.path());
    url.set_query(request.query().filter(|query| !query.is_empty()));
    url.set_fragment(None);
    Some(url.into())
}

/// Upstream's CORS with a development server (`layerBrowserApiCors`): a page
/// named here may send its cookie; a request without an `Origin` is answered as
/// ever. Without a development server nothing changes.
pub fn dev_cors(app: MethodRouter, dev: &DevWeb) -> MethodRouter {
    let Some(origin) = dev.origin.clone() else {
        return app;
    };
    let allowed: Vec<String> = std::iter::once(origin)
        .chain(DESKTOP_ORIGINS.map(str::to_owned))
        .chain(dev.allowed_origins.iter().cloned())
        .collect();
    app.layer(axum::middleware::from_fn(
        move |request: Request, next: Next| {
            let path = request.uri().path();
            let mcp = path == MCP_ROUTE || path.starts_with(MCP_UPSTREAMS);
            let origin = request.headers().get(header::ORIGIN).cloned();
            let known = origin.as_ref().is_some_and(|origin| {
                allowed
                    .iter()
                    .any(|page| page.as_bytes() == origin.as_bytes())
            });
            async move {
                let mut response = next.run(request).await;
                if !mcp {
                    allow(response.headers_mut(), origin, known);
                }
                response
            }
        },
    ))
}

/// `origin` is the request's, `known` whether it may send its cookie.
fn allow(headers: &mut HeaderMap, origin: Option<HeaderValue>, known: bool) {
    if let Some(origin) = origin {
        headers.remove(header::ACCESS_CONTROL_ALLOW_ORIGIN);
        if known {
            headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
        }
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
            HeaderValue::from_static("true"),
        );
        headers.insert(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            HeaderValue::from_static(reply::EXPOSE_HEADERS),
        );
    }
    let varies = headers.get_all(header::VARY).iter().any(|value| {
        value.to_str().is_ok_and(|names| {
            let mut names = names.split(',');
            names.any(|name| name.trim().eq_ignore_ascii_case("origin"))
        })
    });
    if !varies {
        headers.append(header::VARY, HeaderValue::from_static("Origin"));
    }
}
