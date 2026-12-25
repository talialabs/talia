//! Requests from the internet. `cloudflared` ([`talia_tunnel`]) runs on this
//! machine and hands them to the listener that local clients use, so each one
//! comes from 127.0.0.1. That earns it nothing: it is told apart here, marked
//! [`ViaTunnel`], and what its headers say about where it came from is
//! replaced.
//!
//! It is told apart by what no client can leave out. Cloudflare's edge puts
//! `CF-Ray` and `CF-Connecting-IP` on every request, over whatever the client
//! sent, and the tunnel only takes those whose `Host` is its own name. A
//! request of this machine that says the same is taken for one from the
//! internet, which only closes more to it. Should one ever go unmarked, it is
//! treated as a local one, and that too needs a session: every route checks
//! that itself.
//!
//! A route of a feature is closed to a marked request without a session unless
//! it is in [`OPEN`], also a route added later whose author did not think of
//! the internet. What is not a route decides for itself and always did: `/ws`
//! takes a session or its ticket, and `talia-web` serves the web app's files,
//! the environment's descriptor, assets and uploads by signed addresses, and
//! takes traces from a session only.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::uri::{Authority, PathAndQuery};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::MethodRouter;
use talia_app::{HttpRoute, PublicHost, ViaTunnel};
use talia_auth::SessionCheck;

/// The routes that answer the internet without a session, and why. Each checks
/// something else, or gives nothing away.
pub(crate) const OPEN: &[&str] = &[
    // Says whether the browser has a session, and how to get one.
    "/api/auth/session",
    // Take a pairing code: 60 random bits, good once and for five minutes. This
    // is how a device gets its session.
    "/api/auth/browser-session",
    "/oauth/token",
    // Another talia pairs with a code of this one, or shows the token of its
    // link. The decision takes a pairing code too.
    "/oauth/mcp/register",
    "/oauth/mcp/decision",
    "/oauth/mcp/token",
    "/oauth/mcp/revoke",
    // An agent outside (claude.ai, ChatGPT) signs in with these. The documents
    // name the addresses above. The next leads to the app's page for approving,
    // or back to an address the client registered, and the last says for that
    // page which client asks. None gives access: the decision does, for a
    // pairing code or a session that may approve and this page's own token.
    "/.well-known/oauth-protected-resource",
    "/.well-known/oauth-protected-resource/mcp",
    "/.well-known/oauth-authorization-server",
    "/oauth/mcp/authorize",
    "/oauth/mcp/approval",
    "/api/peer-link/client-pairing",
    "/api/links/thread/stream",
    "/api/links/thread/history",
    "/api/links/thread/item",
    // Agents of linked servers, with a bearer token of their own.
    "/mcp",
    "/mcp/up/",
    "/mcp/up/{*name}",
    // Take a session or, as a page cannot set headers there, a ticket of it,
    // which is good for five minutes, also more than once.
    "/ws/voice",
    "/api/preview-stream/ws",
    "/api/preview-stream/download",
    "/api/preview-stream/upload",
    "/api/device-hub",
    "/api/device-hub/",
    "/api/device-hub/{*rest}",
    // A text being read aloud, by the random token of its stream: an audio
    // element cannot send anything else.
    "/api/voice/synthesis/audio",
    // A provider's page sends the browser back with the sign-in's secret state.
    "/api/voice/cloud/openrouter/callback",
    // The account service of Talia Connect asks whether this server is there, and
    // for a code for one device. What it has to show is a note about this very
    // server, signed with the key it gave when the server was linked, good for
    // five minutes and once. Without a link nothing is good.
    "/api/t3-connect/health",
    "/api/t3-connect/mint-credential",
    // Webhooks of a workflow, with the token in the address.
    "/api/hooks/{hook_id}/{token}",
    "/api/hooks/{hook_id}/{token}/",
    // The guest of a link, who has no session. The first takes the invite of the
    // link, 128 bits of signature, once; the others its cookie, and look each
    // time whether the share still works.
    "/api/guest/redeem",
    "/api/guest/session",
    "/api/guest/messages",
    "/api/guest/stream",
    "/api/guest/render",
    "/api/guest/item",
    "/api/guest/history",
    "/api/guest/command-output",
    "/api/guest/attachment",
    "/api/guest/media",
];

/// What Cloudflare puts on every request it hands on.
const EDGE: [HeaderName; 5] = [
    HeaderName::from_static("cf-ray"),
    CLIENT,
    HeaderName::from_static("cf-visitor"),
    HeaderName::from_static("cf-ipcountry"),
    HeaderName::from_static("cdn-loop"),
];

/// The client's address, the one header about it that is believed: the edge
/// sets it itself.
const CLIENT: HeaderName = HeaderName::from_static("cf-connecting-ip");
const FORWARDED_FOR: HeaderName = HeaderName::from_static("x-forwarded-for");
const FORWARDED_PROTO: HeaderName = HeaderName::from_static("x-forwarded-proto");

/// Said of a client whose address is not known. It is nobody's, so it is not
/// this machine's either.
const UNKNOWN: IpAddr = IpAddr::V4(Ipv4Addr::UNSPECIFIED);

/// The whole app of a server that may have a tunnel.
pub(crate) fn told_apart(app: Router, public: Arc<dyn PublicHost>) -> Router {
    app.layer(from_fn_with_state(public, arrive))
}

async fn arrive(
    State(public): State<Arc<dyn PublicHost>>,
    mut request: Request,
    next: Next,
) -> Response {
    // Without a tunnel of its own talia is as upstream.
    let Some(host) = public.configured() else {
        return next.run(request).await;
    };
    let is_named = is_named(&request, &host);
    let headers = request.headers();
    if !is_named && !EDGE.iter().any(|name| headers.contains_key(name)) {
        return next.run(request).await;
    }
    let plain = headers
        .get_all(FORWARDED_PROTO)
        .iter()
        .any(|proto| proto.as_bytes().eq_ignore_ascii_case(b"http"));
    if is_named && plain {
        return to_https(&request, &host);
    }
    replace_origin(request.headers_mut());
    request.extensions_mut().insert(ViaTunnel);
    next.run(request).await
}

/// Whether the request is for the tunnel's own name.
fn is_named(request: &Request, host: &str) -> bool {
    let headers = request.headers().get_all(header::HOST);
    let named = headers.iter().filter_map(|name| name.to_str().ok());
    let addressed = request.uri().authority().map(Authority::as_str);
    named.chain(addressed).any(|name| {
        let name = name.split(':').next().unwrap_or_default();
        name.trim_end_matches('.').eq_ignore_ascii_case(host)
    })
}

/// Cloudflare also answers plain HTTP. A pairing code or a token does not go
/// that way twice.
fn to_https(request: &Request, host: &str) -> Response {
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let path = request
        .uri()
        .path_and_query()
        .map_or("/", PathAndQuery::as_str);
    match HeaderValue::try_from(format!("https://{host}{path}")) {
        Ok(to) => (StatusCode::PERMANENT_REDIRECT, [(header::LOCATION, to)]).into_response(),
        Err(_) => StatusCode::BAD_REQUEST.into_response(),
    }
}

fn replace_origin(headers: &mut HeaderMap) {
    let client = headers
        .get(CLIENT)
        .and_then(|address| address.to_str().ok()?.trim().parse::<IpAddr>().ok())
        .map(|address| address.to_canonical())
        .filter(|address| !address.is_loopback())
        .unwrap_or(UNKNOWN);
    let told: Vec<HeaderName> = headers
        .keys()
        .filter(|name| {
            let name = name.as_str();
            name.starts_with("x-forwarded") || name == "forwarded" || name == "x-real-ip"
        })
        .cloned()
        .collect();
    for name in told {
        headers.remove(name);
    }
    if let Ok(client) = HeaderValue::try_from(client.to_string()) {
        headers.insert(FORWARDED_FOR, client);
    }
    headers.insert(FORWARDED_PROTO, HeaderValue::from_static("https"));
}

/// The route's handler, which a request from the internet reaches only with a
/// session, unless the route is in [`OPEN`]. The route's own checks follow.
pub(crate) fn guarded(route: HttpRoute, sessions: &Arc<dyn SessionCheck>) -> MethodRouter {
    if OPEN.contains(&route.path.as_str()) {
        return route.handler;
    }
    route
        .handler
        .layer(from_fn_with_state(Arc::clone(sessions), needs_session))
}

async fn needs_session(
    State(sessions): State<Arc<dyn SessionCheck>>,
    request: Request,
    next: Next,
) -> Response {
    if request.extensions().get::<ViaTunnel>().is_none() {
        return next.run(request).await;
    }
    let (mut parts, body) = request.into_parts();
    // The route asks again, and a bound token's proof counts once.
    talia_auth::checked_twice(&mut parts.extensions);
    if let Err(refusal) = sessions.authenticate(&parts).await {
        return refusal;
    }
    next.run(Request::from_parts(parts, body)).await
}

#[cfg(test)]
mod tests {
    use axum::body::{Body, to_bytes};
    use axum::handler::Handler as _;
    use axum::routing::{any, any_service};

    use super::*;

    struct Named(Option<&'static str>);

    impl PublicHost for Named {
        fn configured(&self) -> Option<String> {
            self.0.map(str::to_owned)
        }
        fn serving(&self) -> Option<String> {
            None
        }
    }

    const NAME: Named = Named(Some("talia.example.org"));

    /// Answers with what a handler sees.
    fn app(public: Named) -> Router {
        let echo = |request: Request| async move {
            let via = request.extensions().get::<ViaTunnel>().is_some();
            let mut said = vec![format!("via: {via}")];
            for (name, value) in request.headers() {
                said.push(format!("{name}: {}", value.to_str().unwrap()));
            }
            said.sort();
            said.join("\n")
        };
        told_apart(Router::new().fallback(any(echo)), Arc::new(public))
    }

    async fn ask(
        public: Named,
        uri: &str,
        headers: &[(&str, &str)],
    ) -> (StatusCode, HeaderMap, String) {
        let mut request = Request::get(uri);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let request = request.body(Body::empty()).unwrap();
        let answer = any_service(app(public)).call(request, ()).await;
        let (parts, body) = answer.into_parts();
        let body = to_bytes(body, usize::MAX).await.unwrap();
        let body = String::from_utf8(body.to_vec()).unwrap();
        (parts.status, parts.headers, body)
    }

    #[tokio::test]
    async fn a_request_from_the_internet_does_not_say_where_it_comes_from() {
        let host = ("host", "talia.example.org");
        let (status, _, seen) = ask(
            NAME,
            "/x",
            &[
                host,
                ("x-forwarded-for", "127.0.0.1"),
                ("x-forwarded-host", "localhost"),
                ("x-forwarded-proto", "https"),
                ("forwarded", "for=127.0.0.1"),
                ("x-real-ip", "127.0.0.1"),
                ("cf-connecting-ip", "203.0.113.9"),
            ],
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let expected = "cf-connecting-ip: 203.0.113.9\nhost: talia.example.org\nvia: true\n\
                        x-forwarded-for: 203.0.113.9\nx-forwarded-proto: https";
        assert_eq!(seen, expected);
        for odd in ["127.0.0.1", "::1", "::ffff:127.0.0.1", "me", ""] {
            let (_, _, seen) = ask(NAME, "/x", &[host, ("cf-connecting-ip", odd)]).await;
            assert!(seen.contains("x-forwarded-for: 0.0.0.0"), "{odd}: {seen}");
        }
        let (_, _, seen) = ask(NAME, "/x", &[host]).await;
        assert!(seen.contains("x-forwarded-for: 0.0.0.0"), "{seen}");
    }

    #[tokio::test]
    async fn either_the_name_or_a_header_of_the_edge_tells_it_apart() {
        for remote in [
            &[("host", "talia.example.org")][..],
            &[("host", "Talia.Example.org:443")],
            &[("host", "talia.example.org.")],
            // A name that somebody else's rule, or this machine, gives it.
            &[("host", "127.0.0.1:4773"), ("cf-ray", "8a1")],
            &[("host", "localhost"), ("cf-connecting-ip", "203.0.113.9")],
            &[("cdn-loop", "cloudflare")],
            &[("host", "localhost"), ("host", "talia.example.org")],
        ] {
            let (_, _, seen) = ask(NAME, "/", remote).await;
            assert!(seen.contains("via: true"), "{remote:?}: {seen}");
        }
        let absolute = "http://talia.example.org/";
        let (_, _, seen) = ask(NAME, absolute, &[("host", "localhost")]).await;
        assert!(seen.contains("via: true"), "{seen}");

        // This machine's own, and all of them while there is no tunnel.
        let local = [("host", "127.0.0.1:4773"), ("x-forwarded-for", "10.0.0.9")];
        let (_, _, seen) = ask(NAME, "/", &local).await;
        let as_sent = "host: 127.0.0.1:4773\nvia: false\nx-forwarded-for: 10.0.0.9";
        assert_eq!(seen, as_sent);
        let (_, _, seen) = ask(Named(None), "/", &[("cf-ray", "8a1")]).await;
        assert_eq!(seen, "cf-ray: 8a1\nvia: false");
    }

    #[tokio::test]
    async fn plain_http_is_sent_to_https() {
        let plain = [("host", "talia.example.org"), ("x-forwarded-proto", "http")];
        let (status, headers, _) = ask(NAME, "/pair?a=1", &plain).await;
        assert_eq!(status, StatusCode::PERMANENT_REDIRECT);
        assert_eq!(headers["location"], "https://talia.example.org/pair?a=1");
    }
}
