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

/// The colour of one pixel of an 8-bit RGB or RGBA picture, as the browser writes them.
fn colour_at(png: &[u8], x: u32, y: u32) -> anyhow::Result<[u8; 3]> {
    let channels = match (png[24], png[25]) {
        (8, 2) => 3,
        (8, 6) => 4,
        other => anyhow::bail!("a PNG of depth and colour {other:?}"),
    };
    let mut data = Vec::new();
    let mut at = 8;
    while at + 8 <= png.len() {
        let length = u32::from_be_bytes(png[at..at + 4].try_into()?) as usize;
        if &png[at + 4..at + 8] == b"IDAT" {
            data.extend_from_slice(&png[at + 8..at + 8 + length]);
        }
        at += length + 12;
    }
    let mut raw = Vec::new();
    std::io::Read::read_to_end(&mut flate2::read::ZlibDecoder::new(&data[..]), &mut raw)?;
    let stride = size(png).0 as usize * channels;
    let mut before = vec![0_u8; stride];
    for (row, line) in raw.chunks_exact(stride + 1).enumerate() {
        let mut here = line[1..].to_vec();
        for index in 0..stride {
            let left = index.checked_sub(channels).map_or(0, |i| here[i]);
            let up = before[index];
            let corner = index.checked_sub(channels).map_or(0, |i| before[i]);
            let add = match line[0] {
                0 => 0,
                1 => left,
                2 => up,
                3 => u8::try_from((u16::from(left) + u16::from(up)) / 2)?,
                _ => {
                    let guess = i16::from(left) + i16::from(up) - i16::from(corner);
                    let far = |one: u8| (guess - i16::from(one)).abs();
                    if far(left) <= far(up) && far(left) <= far(corner) {
                        left
                    } else if far(up) <= far(corner) {
                        up
                    } else {
                        corner
                    }
                }
            };
            here[index] = here[index].wrapping_add(add);
        }
        if row == y as usize {
            let first = x as usize * channels;
            return Ok([here[first], here[first + 1], here[first + 2]]);
        }
        before = here;
    }
    anyhow::bail!("no row {y}")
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
    // A band of its own colour in each strip, and a picture put off until it is scrolled to.
    keep(
        &server,
        "<!doctype html><style>html,body{margin:0}div{height:1600px}</style>\
         <div style='background:#f00'></div><div style='background:#0f0'></div>\
         <div style='background:#00f'></div>\
         <img loading='lazy' width='400' height='200' style='display:block' \
         src=\"data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='400' \
         height='200'><rect width='400' height='200' fill='%23ff0'/></svg>\">",
    )?;
    for (from, tall, colour) in [
        (0, 1600, [255, 0, 0]),
        (1600, 1600, [0, 255, 0]),
        (3200, 1600, [0, 0, 255]),
        (4800, 200, [255, 255, 0]),
    ] {
        let one = format!("{}&from={from}", query("t", 400, 1));
        let (status, _, png) = ask(server.address, Some("reader"), &one).await?;
        assert_eq!(status, 200, "from {from}");
        assert_eq!((size(&png), page_height(&png)), ((400, tall), 5000));
        assert_eq!(colour_at(&png, 200, tall / 2)?, colour, "from {from}");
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
