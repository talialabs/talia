//! Drawing an agent's page, with a real browser.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use talia_kernel::{PagePicture, PageRenderer, PageToDraw};

use crate::support::{PATIENCE, Server, installed_browser};

fn page(body: &str) -> PageToDraw {
    PageToDraw {
        html: format!("<!doctype html><style>html,body{{margin:0}}</style>{body}"),
        fragment: "#t=1".to_owned(),
    }
}

fn said(picture: &PagePicture) -> Vec<&str> {
    let messages = picture.console.iter();
    messages.map(|message| message.text.as_str()).collect()
}

/// A server on this machine, which counts who gets through to it.
async fn listening() -> anyhow::Result<(u16, Arc<AtomicUsize>)> {
    let listener = tokio::net::TcpListener::bind("0.0.0.0:0").await?;
    let port = listener.local_addr()?.port();
    let reached = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&reached);
    tokio::spawn(async move {
        while listener.accept().await.is_ok() {
            counted.fetch_add(1, Ordering::SeqCst);
        }
    });
    Ok((port, reached))
}

/// The drawing browsers of this test's process: their pids and folders.
pub(crate) fn drawing() -> Vec<(u32, PathBuf)> {
    let marker = format!("talia-html-preview-{}-", std::process::id());
    let Ok(processes) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    processes
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let pid = entry.file_name().to_str()?.parse().ok()?;
            let line = std::fs::read(entry.path().join("cmdline")).ok()?;
            let line = String::from_utf8_lossy(&line);
            let profile = line
                .split('\0')
                .find_map(|argument| argument.strip_prefix("--user-data-dir="))?;
            profile
                .contains(&marker)
                .then(|| (pid, PathBuf::from(profile)))
        })
        .collect()
}

/// The PNG's own width and height.
fn size(png: &str) -> anyhow::Result<(u64, u64)> {
    let header = STANDARD.decode(png.get(..32).unwrap_or_default())?;
    let number = |at: usize| {
        let bytes = header.get(at..at + 4).and_then(|four| four.try_into().ok());
        bytes.map(u32::from_be_bytes).map(u64::from)
    };
    let both = number(16).zip(number(20));
    both.ok_or_else(|| anyhow::anyhow!("not a PNG"))
}

/// What upstream's `headlessChrome.ts` made of the same pages
/// (`tests/upstream/render.record.ts`).
#[tokio::test]
async fn pages_come_out_as_upstream_draws_them() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        return Ok(());
    };
    let server = Server::start(Some(&browser)).await?;
    let recorded: Value = serde_json::from_str(include_str!("../fixtures/render.json"))?;
    let widths: Vec<u32> = serde_json::from_value(recorded["widths"].clone())?;
    let cases = recorded["cases"].as_array().into_iter().flatten();
    for case in cases {
        let name = case["name"].as_str().unwrap_or_default();
        let drawn = PageToDraw {
            html: case["html"].as_str().unwrap_or_default().to_owned(),
            fragment: case["fragment"].as_str().unwrap_or_default().to_owned(),
        };
        let width = u32::try_from(case["width"].as_u64().unwrap_or_default())?;
        let light = case["light"] == true;
        let picture = server.renderer.picture(drawn.clone(), width, light).await?;
        let mut console: Vec<Value> = picture
            .console
            .iter()
            .map(|message| json!({ "level": message.level, "text": message.text }))
            .collect();
        let mut expected: Vec<Value> = serde_json::from_value(case["consoleMessages"].clone())?;
        // Chromium says these two from two processes, in either order.
        if name == "what is not to be had" {
            console.sort_by_key(Value::to_string);
            expected.sort_by_key(Value::to_string);
        }
        assert_eq!(console, expected, "{name}");
        assert_eq!(picture.content_height, case["contentHeight"], "{name}");
        assert_eq!(picture.captured_height, case["capturedHeight"], "{name}");
        let (wide, high) = size(&picture.png)?;
        assert_eq!(json!([wide, high]), case["picture"], "{name}");
        let heights = server.renderer.heights(drawn, &widths).await;
        assert_eq!(json!(heights), case["heights"], "{name}");
    }
    assert_eq!(drawing(), []);
    Ok(())
}

#[tokio::test]
async fn a_pictured_page_reaches_nothing_of_this_machine() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        return Ok(());
    };
    let server = Server::start(Some(&browser)).await?;
    let (port, reached) = listening().await?;
    let secret = server.home.path().join("secret.txt");
    std::fs::write(&secret, "the-servers-own-words")?;
    let secret = format!("file://{}", secret.display());
    let tried = format!(
        "<script>
           const tries = ['http://127.0.0.1:{port}/a', 'http://localhost:{port}/b',
             'http://[::1]:{port}/c', 'http://0.0.0.0:{port}/d', '{secret}'];
           for (const url of tries) {{
             const request = new XMLHttpRequest();
             try {{ request.open('GET', url, false); request.send();
                    console.log('got ' + request.responseText); }}
             catch (error) {{ console.log('refused'); }}
           }}
           new WebSocket('ws://127.0.0.1:{port}/e');
           console.log('webrtc ' + typeof RTCPeerConnection, 'cookie [' + document.cookie + ']');
         </script>
         <img src='http://127.0.0.1:{port}/f'><img src='{secret}'>
         <iframe src='http://127.0.0.1:{port}/g'></iframe><iframe src='{secret}'></iframe>
         <link rel='prefetch' href='http://127.0.0.1:{port}/h'>
         <link rel='preconnect' href='http://127.0.0.1:{port}'>
         <a id='save' download='kept-by-the-page.txt' href='data:text/plain,x'>save</a>
         <script>document.getElementById('save').click()</script>"
    );
    let picture = server.renderer.picture(page(&tried), 728, false).await?;
    let said = said(&picture);
    let refused = said.iter().filter(|text| **text == "refused").count();
    assert_eq!(refused, 5, "{said:?}");
    assert!(said.contains(&"webrtc undefined cookie []"), "{said:?}");
    assert!(
        !said
            .iter()
            .any(|text| text.contains("the-servers-own-words")),
        "{said:?}"
    );
    assert_eq!(reached.load(Ordering::SeqCst), 0, "{said:?}");

    // Nor does it leave a file.
    assert_eq!(found(server.home.path(), "kept-by-the-page.txt"), 0);

    // Nor by taking the whole page elsewhere.
    let away = format!("<script>location.replace('http://127.0.0.1:{port}/away')</script>");
    let _ = server.renderer.picture(page(&away), 728, false).await;
    assert_eq!(reached.load(Ordering::SeqCst), 0);
    Ok(())
}

/// How many files of that name are under `folder`.
fn found(folder: &std::path::Path, name: &str) -> usize {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .map(|entry| {
            let kind = entry.file_type();
            if kind.is_ok_and(|kind| kind.is_dir()) {
                found(&entry.path(), name)
            } else {
                usize::from(entry.file_name() == name)
            }
        })
        .sum()
}

/// Waits, in real time, until `done`.
pub(crate) async fn until(what: &str, mut done: impl FnMut() -> bool) -> anyhow::Result<()> {
    tokio::time::timeout(PATIENCE, async {
        while !done() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .map_err(|_| anyhow::anyhow!("still waiting for {what}"))
}

#[tokio::test]
async fn a_page_that_never_ends_is_given_up_and_its_browser_killed() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        return Ok(());
    };
    let server = Server::start(Some(&browser)).await?;
    let endless = page("<script>for (;;) {}</script>");

    for measuring in [false, true] {
        let renderer: Arc<dyn PageRenderer> = Arc::clone(&server.renderer);
        let drawn = endless.clone();
        let render = tokio::spawn(async move {
            if measuring {
                Err(format!("{:?}", renderer.heights(drawn, &[728]).await))
            } else {
                let picture = renderer.picture(drawn, 728, false).await;
                Ok(picture.map_err(|error| error.to_string()).map(drop))
            }
        });
        until("a browser", || !drawing().is_empty()).await?;
        let (_, profile) = drawing().remove(0);
        // A profile of its own, outside everything the server keeps.
        assert!(!profile.starts_with(server.home.path()), "{profile:?}");
        // The clock runs on to the limit.
        tokio::time::pause();
        let outcome = render.await?;
        tokio::time::resume();
        match outcome {
            Ok(picture) => assert_eq!(
                picture,
                Err("Headless Chrome could not render the page: the page did not finish loading within 20 seconds.".to_owned())
            ),
            Err(heights) => assert_eq!(heights, "None"),
        }
        until("the browser to go", || drawing().is_empty()).await?;
        let folder = profile.parent().map(PathBuf::from).unwrap_or(profile);
        until("its folder to go", || !folder.exists()).await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_page_cannot_make_the_server_hold_much() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        return Ok(());
    };
    let server = Server::start(Some(&browser)).await?;

    let flood =
        page("<script>for (let i = 0; i < 500; i++) console.log('x'.repeat(100000))</script>");
    let picture = server.renderer.picture(flood, 728, false).await?;
    let said = said(&picture);
    assert_eq!(said.len(), 21);
    assert_eq!(said[0], format!("{}…", "x".repeat(500)));
    assert_eq!(said[20], "480 more console messages were omitted.");

    // One message longer than a browser is listened to.
    let one = page("<script>console.log('\\u0001'.repeat(2e7))</script>");
    let refused = server.renderer.picture(one, 728, false).await;
    assert_eq!(
        refused.map(drop).map_err(|error| error.to_string()),
        Err(
            "Headless Chrome could not render the page: the browser exited unexpectedly."
                .to_owned()
        )
    );

    // The page asks for itself: the first answer was the navigation's.
    let again = page(
        "<div id='got'></div><script>
           let got = 0;
           for (let i = 0; i < 200; i++) {
             const request = new XMLHttpRequest();
             try { request.open('GET', '/page.html', false); request.send(); got++; }
             catch (error) {}
           }
           document.getElementById('got').style.height = got * 10 + 'px';
         </script>",
    );
    let picture = server.renderer.picture(again, 728, false).await?;
    assert_eq!(picture.content_height, 310);
    assert_eq!(drawing(), []);
    Ok(())
}

#[tokio::test]
async fn a_render_that_is_given_up_leaves_nothing() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        return Ok(());
    };
    let server = Server::start(Some(&browser)).await?;
    let endless = page("<script>for (;;) {}</script>");

    // By the call that asked for it, then by a server that stops.
    for stops in [false, true] {
        let renderer = Arc::clone(&server.renderer);
        let drawn = endless.clone();
        let render = tokio::spawn(async move { renderer.picture(drawn, 728, false).await });
        until("a browser", || !drawing().is_empty()).await?;
        let (_, profile) = drawing().remove(0);
        if stops {
            for (_, hook) in &server.app.stop {
                hook().await.map_err(|error| anyhow::anyhow!("{error}"))?;
            }
            let refused = render.await?.map(drop).map_err(|error| error.to_string());
            let why = "Headless Chrome could not render the page: the server is stopping.";
            assert_eq!(refused, Err(why.to_owned()));
        } else {
            render.abort();
        }
        until("the browser to go", || drawing().is_empty()).await?;
        let folder = profile.parent().map(PathBuf::from).unwrap_or(profile);
        until("its folder to go", || !folder.exists()).await?;
    }
    assert!(
        server
            .renderer
            .picture(page("late"), 728, false)
            .await
            .is_err()
    );
    assert_eq!(server.renderer.heights(page("late"), &[728]).await, None);
    Ok(())
}
