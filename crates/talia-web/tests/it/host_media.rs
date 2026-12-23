//! `assets.createUrl` of a picture only a login gets, and the address it gives
//! back: what the host's crate is then asked for.

use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use futures_util::StreamExt as _;
use serde_json::json;
use talia_app::{Feature, Registry, RpcRequest};
use talia_kernel::{Cause, HostMedia, HostMediaAnswer, HostMediaRequest, HostMediaUrl};

use crate::support::Server;

#[derive(Default)]
struct Host(Mutex<Vec<HostMediaRequest>>);

#[async_trait]
impl HostMedia for Host {
    fn claim(&self, url: &str) -> Option<HostMediaUrl> {
        Some(HostMediaUrl {
            fetch_url: format!("{url}?raw"),
            file_name: "a.png".to_owned(),
            immutable: false,
        })
    }

    async fn fetch(&self, request: HostMediaRequest) -> Result<Option<HostMediaAnswer>, Cause> {
        let mut asked = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        asked.push(request);
        Ok(Some(HostMediaAnswer {
            status: 200,
            headers: [("content-type".to_owned(), "image/png".to_owned())].into(),
            body: futures_util::stream::iter([Ok(b"pixels".to_vec())]).boxed(),
        }))
    }
}

struct Hosts(Arc<Host>);

impl Feature for Hosts {
    fn name(&self) -> &'static str {
        "test host"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<dyn HostMedia>(self.0.clone());
    }
}

#[tokio::test]
async fn the_signed_address_asks_the_host_for_what_was_named() {
    let host = Arc::new(Host::default());
    let server = Server::start_with(None, &[&Hosts(host.clone())]).await;
    let resource = json!({
        "_tag": "github-media",
        "cwd": "/work/checkout",
        "url": "https://github.com/a/b/blob/main/a.png",
        "repository": "a/b",
    });
    let request = RpcRequest::local("assets.createUrl", json!({ "resource": resource }));
    let answer = server.app.rpc.call(request).await.expect("an address");
    let address = answer["relativeUrl"].as_str().expect("a URL");

    let shown = server.get(address).await;
    assert_eq!((shown.status, &shown.body[..]), (200, &b"pixels"[..]));
    let asked = host.0.lock().unwrap_or_else(PoisonError::into_inner);
    let asked: Vec<_> = asked
        .iter()
        .map(|asked| (&*asked.url, &*asked.cwd, asked.repository.as_deref()))
        .collect();
    let url = "https://github.com/a/b/blob/main/a.png?raw";
    assert_eq!(asked, [(url, "/work/checkout", Some("a/b"))]);
}
