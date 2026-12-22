//! The one thing that goes to a linked environment beside `/mcp`: the file of a
//! move, to the address it signed (`ThreadHandoff.ts`, `upload`).

use std::time::Duration;

use hyper::header::{HeaderMap, HeaderValue};
use hyper::{Method, Uri};
use talia_kernel::AgentToolFailure;

use super::client::failure;
use crate::links::PeerLinks;
use crate::transport::Body;

/// What upstream's `fetch` waits for an answer.
const PATIENCE: Duration = Duration::from_secs(300);

/// The signed path on the linked environment. The path comes from over there,
/// and must not name another host for the file to go to.
fn address(base: &str, relative: &str) -> Option<String> {
    if !relative.starts_with('/') {
        return None;
    }
    let base = base.trim_end_matches('/');
    let url = format!("{base}{relative}");
    let host = |url: &str| url.parse::<Uri>().ok()?.authority().cloned();
    (host(&url)? == host(base)?).then_some(url)
}

pub(crate) async fn send(
    links: &PeerLinks,
    environment: &str,
    relative_url: &str,
    content_type: &str,
    bytes: Vec<u8>,
) -> Result<(u16, String), AgentToolFailure> {
    let peer = links.resolve(environment).await;
    let peer = peer.map_err(|failed| failure("orchestration_error", failed.message.clone()))?;
    let unsent = || {
        failure(
            "orchestration_error",
            "The linked environment stopped answering mid-upload.",
        )
    };
    let url = address(&peer.url, relative_url).ok_or_else(unsent)?;
    let content_type = HeaderValue::from_str(content_type).map_err(|_| unsent())?;
    let body = Body::Bytes(content_type, bytes);
    let sent = links
        .transport()
        .send(Method::POST, &url, HeaderMap::new(), body);
    let reply = tokio::time::timeout(PATIENCE, sent).await;
    let reply = reply.map_err(|_| unsent())?.map_err(|_| unsent())?;
    Ok((
        reply.status,
        String::from_utf8_lossy(&reply.body).into_owned(),
    ))
}

#[cfg(test)]
mod tests {
    use super::address;

    #[test]
    fn a_signed_path_stays_on_the_linked_host() {
        let base = "http://box.example:3773";
        assert_eq!(
            address(base, "/api/attachments/upload/a.b"),
            Some("http://box.example:3773/api/attachments/upload/a.b".to_owned())
        );
        for elsewhere in [
            "@other.example/x",
            ".other.example/x",
            "http://other.example/x",
            "",
        ] {
            assert_eq!(address(base, elsewhere), None, "{elsewhere}");
        }
        // Two slashes after the host are part of the path.
        assert_eq!(
            address("http://box.example/", "//other.example/x"),
            Some("http://box.example//other.example/x".to_owned())
        );
    }
}
