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
    assert_eq!(size(&png), (800, 600));
    assert_eq!(page_height(&png), 300);
    server.stop().await
}

/// The picture's own width and height.
fn size(png: &[u8]) -> (u32, u32) {
    let number = |at: usize| u32::from_be_bytes([png[at], png[at + 1], png[at + 2], png[at + 3]]);
    (number(16), number(20))
}

/// What the chunk after the header says of the whole page.
fn page_height(png: &[u8]) -> u32 {
    assert_eq!(&png[37..41], b"taHt");
    u32::from_be_bytes([png[41], png[42], png[43], png[44]])
}

#[tokio::test]
async fn a_long_page_comes_in_strips_to_its_end() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        return Ok(());
    };
    let server = Server::start(Some(&browser)).await?;
    keep(
        &server,
        "<!doctype html><style>html,body{margin:0}</style><div style='height:5000px'></div>",
    )?;
    for (from, tall) in [(0, 1600), (3200, 1600), (4800, 200)] {
        let one = format!("{}&from={from}", query("t", 400, 1));
        let (status, _, png) = ask(server.address, Some("reader"), &one).await?;
        assert_eq!(status, 200, "from {from}");
        assert_eq!((size(&png), page_height(&png)), ((400, tall), 5000));
    }
    let past = format!("{}&from=6400", query("t", 400, 1));
    assert_eq!(ask(server.address, Some("reader"), &past).await?.0, 416);
    server.stop().await
}

#[tokio::test]
async fn reading_downloads_no_browser_and_says_what_to_do() -> anyhow::Result<()> {
    let server = Server::start(None).await?;
    keep(&server, "<!doctype html>x")?;
    let one = query("t", 400, 1);
    let answer = ask(server.address, Some("reader"), &one);
    let (status, _, body) = tokio::time::timeout(crate::support::PATIENCE, answer).await??;
    assert_eq!(status, 503);
    let words = String::from_utf8(body)?;
    assert!(words.contains("no browser to draw pages with"), "{words}");
    assert!(!server.home.path().join("userdata/tools").exists());
    assert!(!server.home.path().join("tools").exists());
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
    until("a browser", || browsers() >= 1).await?;
    // However many a reader asks for, one of the server's two browsers draws them: the other
    // is left to the agents. There is time for a second to have started.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(browsers(), 1);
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
