//! `GET /api/talia/page-picture`, talia's own route: who may ask, for what, and that the browser
//! ends with the caller.

use std::time::Duration;

use http_body_util::{BodyExt as _, Empty};
use hyper::body::Bytes;
use hyper::header::{AUTHORIZATION, CONTENT_TYPE};
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;

use crate::render::{drawing, until};
use crate::support::{Server, installed_browser};

const ID: &str = "t-0f8fad5b-d9cb-469f-a165-70867728950e-html";

async fn ask(
    address: std::net::SocketAddr,
    token: Option<&str>,
    query: &str,
) -> anyhow::Result<(u16, String, Vec<u8>)> {
    let mut request =
        hyper::Request::get(format!("http://{address}/api/talia/page-picture?{query}"));
    if let Some(token) = token {
        request = request.header(AUTHORIZATION, format!("Bearer {token}"));
    }
    let client = Client::builder(TokioExecutor::new()).build_http();
    let response = client.request(request.body(Empty::<Bytes>::new())?).await?;
    let status = response.status().as_u16();
    let kind = response.headers().get(CONTENT_TYPE);
    let kind = kind.and_then(|kind| kind.to_str().ok()).unwrap_or_default();
    let kind = kind.to_owned();
    let body = response.into_body().collect().await?.to_bytes();
    Ok((status, kind, body.to_vec()))
}

fn query(thread: &str, width: u32, scale: u32) -> String {
    format!("thread={thread}&page={ID}&width={width}&scale={scale}&appearance=dark")
}

fn keep(server: &Server, html: &str) -> anyhow::Result<()> {
    let folder = server.home.path().join("userdata/attachments");
    std::fs::create_dir_all(&folder)?;
    std::fs::write(folder.join(format!("{ID}.html")), html)?;
    Ok(())
}

#[tokio::test]
async fn only_who_may_read_gets_only_a_page_the_thread_has() -> anyhow::Result<()> {
    let server = Server::start(None).await?;
    let at = server.address;
    let good = query("t", 400, 1);
    assert_eq!(ask(at, None, &good).await?.0, 401);
    assert_eq!(ask(at, Some("stranger"), &good).await?.0, 403);
    // Nothing is stored yet, and another thread has no such page.
    assert_eq!(ask(at, Some("reader"), &good).await?.0, 410);
    keep(&server, "<!doctype html>x")?;
    assert_eq!(ask(at, Some("reader"), &query("u", 400, 1)).await?.0, 400);
    server.stop().await
}

#[tokio::test]
async fn a_page_comes_back_as_a_picture_at_the_asked_scale() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        return Ok(());
    };
    let server = Server::start(Some(&browser)).await?;
    keep(
        &server,
        "<!doctype html><style>html,body{margin:0}</style><div style='height:300px'></div>",
    )?;
    let (status, kind, png) = ask(server.address, Some("reader"), &query("t", 400, 2)).await?;
    assert_eq!((status, kind.as_str()), (200, "image/png"));
    let number = |at: usize| u32::from_be_bytes([png[at], png[at + 1], png[at + 2], png[at + 3]]);
    assert_eq!((number(16), number(20)), (800, 600));
    server.stop().await
}

#[tokio::test]
async fn the_browser_ends_when_the_caller_leaves_and_only_so_many_wait() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        return Ok(());
    };
    let server = Server::start(Some(&browser)).await?;
    keep(&server, "<!doctype html><script>for(;;){}</script>")?;
    let at = server.address;
    let asking: Vec<_> = (0..8)
        .map(|_| tokio::spawn(async move { ask(at, Some("reader"), &query("t", 400, 1)).await }))
        .collect();
    // A browser's own processes name its folder too.
    let browsers = || {
        let folders: std::collections::HashSet<_> =
            drawing().into_iter().map(|(_, folder)| folder).collect();
        folders.len()
    };
    until("two browsers", || browsers() >= 2).await?;
    // Two draw, however many wait.
    assert_eq!(browsers(), 2);
    // The places are full once all eight have arrived.
    tokio::time::timeout(crate::support::PATIENCE, async {
        loop {
            let one = query("t", 400, 1);
            let ninth = ask(at, Some("reader"), &one);
            if let Ok(Ok((503, ..))) = tokio::time::timeout(Duration::from_millis(500), ninth).await
            {
                return;
            }
        }
    })
    .await?;
    for one in &asking {
        one.abort();
    }
    // Well before the 20 seconds a capture may take for each of the eight.
    until("the browsers to go", || drawing().is_empty()).await?;
    server.stop().await
}
