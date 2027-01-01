//! The file picker and copy and cut inside a frame of another site, which
//! Chromium runs in a process of its own.
//!
//! The pinned headless shell isolates no sites. A response that asks for an
//! origin-keyed agent cluster gets a process of its own, so the frames' do.

use std::time::Duration;

use anyhow::Context as _;
use axum::Router;
use axum::http::header::{CONTENT_TYPE, HeaderName};
use axum::response::Html;
use axum::routing::get;
use http_body_util::{BodyExt as _, Full};
use hyper::body::Bytes;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use serde_json::{Value, json};
use talia_preview::tools::broker::Operation;

use crate::agent::World;
use crate::frames::until_apart;
use crate::support::{PATIENCE, Server, Viewer, installed_browser};

/// The frame's document. It tells the top page's title what was done in it.
const FRAME: &str = "<!doctype html><title>inner</title>\
    <style>body{margin:0} button,input,p{position:fixed;left:0;margin:0;width:200px;height:40px}\
      input[type=file]{display:none}</style>\
    <input id=one type=file accept='.txt'><input id=many type=file multiple>\
    <button style='top:0' onclick='one.click()'>one</button>\
    <button style='top:50px' onclick='many.click()'>many</button>\
    <button style='top:100px' onclick='leave()'>leave</button>\
    <input id=field style='top:150px' value='cut out of the frame'>\
    <p id=words style='top:200px'>words in the frame</p>\
    <script>\
      const say = (words) => top.postMessage(words, '*');\
      for (const input of [one, many]) input.onchange = async () => {\
        const told = [];\
        for (const file of input.files)\
          told.push(file.name + ':' + file.type + ':' + await file.text());\
        say(input.id + ' ' + told.join(','));\
      };\
      field.oninput = () => say('field [' + field.value + ']');\
      const leave = () => {\
        const home = location.hostname[0] === 'a';\
        if (!home && !location.search) location.search = 'again';\
        else location.href = 'http://' + (home ? 'b' : 'a') + '.localhost:' + location.port\
          + (home ? '/frame' : '/plain');\
      };\
      addEventListener('load', () =>\
        say('ready ' + location.hostname[0] + location.pathname + location.search));\
      onblur = () => say('left');\
      onmousemove = () => say('under the pointer');\
    </script>";

/// Three sites on one port: `a.localhost` has the page, `b.localhost` the frame
/// in its top left corner, and `c.localhost` the frame in that frame.
struct Sites {
    page: String,
    /// The page whose frame holds the frame.
    nested: String,
}

async fn sites() -> anyhow::Result<Sites> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let holding = |title: &str, source: String| {
        format!(
            "<!doctype html><title>{title}</title>\
             <style>body{{margin:0}} iframe{{position:fixed;left:0;top:0;width:300px;\
               height:300px;border:0}}</style>\
             <iframe id=frame src='{source}'></iframe>\
             <script>let beside = false; onmousedown = () => {{ beside = true; }};\
               onmessage = (event) => {{\
                 if (event.data !== 'left') document.title = event.data;\
                 else if (beside) document.title = 'left the frame'; }};\
               onkeydown = (event) => {{ if (event.key === 'Delete') frame.remove(); }};\
             </script>"
        )
    };
    let outer = holding("outer", format!("http://b.localhost:{port}/frame"));
    let nested = holding("nested", format!("http://b.localhost:{port}/middle"));
    let middle = holding("middle", format!("http://c.localhost:{port}/frame"));
    let own_process = || {
        let cluster = HeaderName::from_static("origin-agent-cluster");
        [(cluster, "?1")]
    };
    let router = Router::new()
        .route("/", get(move || async move { Html(outer) }))
        // Without the header: a frame here is in the page's own process.
        .route("/plain", get(|| async { Html(FRAME) }))
        .route("/nested", get(move || async move { Html(nested) }))
        .route(
            "/middle",
            get(move || async move { (own_process(), Html(middle)) }),
        )
        .route(
            "/frame",
            get(move || async move { (own_process(), Html(FRAME)) }),
        );
    tokio::spawn(async move { axum::serve(listener, router).await });
    Ok(Sites {
        page: format!("http://a.localhost:{port}/"),
        nested: format!("http://a.localhost:{port}/nested"),
    })
}

async fn click(viewer: &mut Viewer, y: u32) -> anyhow::Result<()> {
    click_at(viewer, 100, y).await
}

/// Takes the pictures that wait and answers them, as the app does all the
/// time: a viewer that leaves them unread holds up what the page draws, and a
/// click on a document that was never drawn goes nowhere.
async fn caught_up(viewer: &mut Viewer) -> anyhow::Result<()> {
    let reading = viewer.until_pictures(usize::MAX);
    match tokio::time::timeout(Duration::from_millis(500), reading).await {
        Ok(read) => read,
        Err(_) => Ok(()),
    }
}

async fn click_at(viewer: &mut Viewer, x: u32, y: u32) -> anyhow::Result<()> {
    caught_up(viewer).await?;
    for action in ["down", "up"] {
        viewer
            .send(json!({
                "type": "mouse", "action": action, "x": x, "y": y,
                "button": "left", "buttons": u32::from(action == "down"),
                "clickCount": 1, "modifiers": 0,
            }))
            .await?;
    }
    Ok(())
}

async fn key(viewer: &mut Viewer, key: &str, code: &str, modifiers: u32) -> anyhow::Result<()> {
    for action in ["down", "up"] {
        viewer
            .send(json!({
                "type": "key", "action": action, "key": key, "code": code,
                "modifiers": modifiers,
            }))
            .await?;
    }
    Ok(())
}

/// Moves the pointer over the frame until the frame says so. A frame that was just
/// loaded is not drawn yet: what points at it meets the page below, and no person
/// sees anything to click there.
async fn over_the_frame(server: &Server, viewer: &mut Viewer, y: u32) -> anyhow::Result<()> {
    let moving = async {
        for step in 0.. {
            viewer
                .send(json!({
                    "type": "mouse", "action": "move", "x": 100 + step % 2, "y": y,
                    "button": "none", "buttons": 0, "clickCount": 0, "modifiers": 0,
                }))
                .await?;
            caught_up(viewer).await?;
            if server.tab().await?["navStatus"]["title"] == "under the pointer" {
                break;
            }
        }
        anyhow::Ok(())
    };
    tokio::time::timeout(PATIENCE, moving).await?
}

async fn offer(
    server: &Server,
    viewer: &mut Viewer,
    y: u32,
    seen: &mut Vec<Value>,
) -> anyhow::Result<Value> {
    over_the_frame(server, viewer, y).await?;
    click(viewer, y).await?;
    let offered = viewer
        .until_said(|said| said["type"] == "fileChooser" && !seen.contains(&said["id"]))
        .await?;
    seen.push(offered["id"].clone());
    Ok(offered)
}

/// Uploads `files` (name, type, content) to the offer, as the ticket's holder.
async fn give(
    server: &Server,
    tab: &str,
    offer: &Value,
    ticket: &str,
    files: &[(&str, &str, &str)],
) -> anyhow::Result<u16> {
    let mut body = String::new();
    for (name, mime_type, content) in files {
        body.push_str(&format!(
            "--edge\r\nContent-Disposition: form-data; name=\"files\"; filename=\"{name}\"\r\n\
             Content-Type: {mime_type}\r\n\r\n{content}\r\n"
        ));
    }
    body.push_str("--edge--\r\n");
    let chooser = offer["id"].as_str().unwrap_or_default();
    let request = hyper::Request::builder()
        .method("POST")
        .uri(format!(
            "http://{}/api/preview-stream/upload?threadId=t1&tabId={tab}&chooser={chooser}\
             &wsTicket={ticket}",
            server.address
        ))
        .header(CONTENT_TYPE, "multipart/form-data; boundary=edge")
        .body(Full::new(Bytes::from(body)))?;
    let client = Client::builder(TokioExecutor::new()).build_http::<Full<Bytes>>();
    let response = client.request(request).await?;
    let status = response.status().as_u16();
    response.into_body().collect().await?;
    Ok(status)
}

async fn titled(server: &Server, wanted: &str) -> anyhow::Result<()> {
    server
        .until(|tab| tab["navStatus"]["title"] == wanted)
        .await
        .map(drop)
}

/// The page's own key, which takes its frame away: a click beside the frame
/// gives the page the focus first. The browser gives keys to the frame until it
/// has heard of that from the page, which no person is fast enough to meet: the
/// frame is told afterwards.
async fn remove_frame(server: &Server, viewer: &mut Viewer) -> anyhow::Result<()> {
    click_at(viewer, 400, 400).await?;
    titled(server, "left the frame").await?;
    key(viewer, "Delete", "Delete", 0).await
}

async fn closed(viewer: &mut Viewer, offer: &Value) -> anyhow::Result<()> {
    viewer
        .until_said(|said| said["type"] == "fileChooserClosed" && said["id"] == offer["id"])
        .await
        .map(drop)
}

/// A tab on `address` whose frame has loaded, and the person holding it.
async fn held(server: &Server, address: &str) -> anyhow::Result<(String, Viewer)> {
    let tab = server.open_tab(address).await?;
    let frame = if address.ends_with("nested") {
        "ready c/frame"
    } else {
        "ready b/frame"
    };
    titled(server, frame).await?;
    let mut viewer = server.watch(&tab, "operator").await?;
    viewer
        .until_said(|said| said["type"] == "control" && said["controller"] == "you")
        .await?;
    Ok((tab, viewer))
}

#[tokio::test]
async fn the_person_gives_a_frame_of_another_site_its_files() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let sites = sites().await?;
    let server = Server::start(Some(&browser)).await?;
    let (tab, mut viewer) = held(&server, &sites.page).await?;
    let mut watcher = server.watch(&tab, "reader").await?;
    let mut seen = Vec::new();

    let asked = offer(&server, &mut viewer, 20, &mut seen).await?;
    assert_eq!(
        asked,
        json!({
            "type": "fileChooser", "id": asked["id"],
            "multiple": false, "accept": ".txt",
        })
    );
    let two = [
        ("a.txt", "text/plain", "first"),
        ("b.json", "application/json", "{}"),
    ];
    assert_eq!(give(&server, &tab, &asked, "reader", &two).await?, 403);
    assert_eq!(give(&server, &tab, &asked, "operator", &two).await?, 204);
    // A picker of one file takes the first.
    titled(&server, "one a.txt:text/plain:first").await?;
    closed(&mut viewer, &asked).await?;
    // Only the one who holds the tab was asked: the close reaches everybody.
    closed(&mut watcher, &asked).await?;
    assert!(
        watcher
            .said
            .iter()
            .all(|said| said["type"] != "fileChooser"),
        "{:?}",
        watcher.said
    );

    let asked = offer(&server, &mut viewer, 70, &mut seen).await?;
    assert_eq!(asked["multiple"], true);
    assert_eq!(give(&server, &tab, &asked, "operator", &two).await?, 204);
    titled(
        &server,
        "many a.txt:text/plain:first,b.json:application/json:{}",
    )
    .await?;

    // Another document in the frame takes its picker with it: of the same
    // site, back in the page's process, and out of it again.
    for loaded in ["ready b/frame?again", "ready a/plain", "ready b/frame"] {
        let asked = offer(&server, &mut viewer, 20, &mut seen).await?;
        click(&mut viewer, 120).await?;
        closed(&mut viewer, &asked).await?;
        assert_eq!(give(&server, &tab, &asked, "operator", &two).await?, 409);
        titled(&server, loaded).await?;
        let asked = offer(&server, &mut viewer, 20, &mut seen).await?;
        assert_eq!(give(&server, &tab, &asked, "operator", &two).await?, 204);
        titled(&server, "one a.txt:text/plain:first").await?;
    }

    // And so does the frame's removal.
    let asked = offer(&server, &mut viewer, 20, &mut seen).await?;
    remove_frame(&server, &mut viewer).await?;
    closed(&mut viewer, &asked).await?;
    assert_eq!(give(&server, &tab, &asked, "operator", &two).await?, 409);
    server.stop().await
}

#[tokio::test]
async fn a_frame_in_a_frame_of_other_sites_is_asked_for_files_too() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let sites = sites().await?;
    let server = Server::start(Some(&browser)).await?;
    let (tab, mut viewer) = held(&server, &sites.nested).await?;
    let asked = offer(&server, &mut viewer, 20, &mut Vec::new()).await?;
    let one = [("c.txt", "text/plain", "third")];
    assert_eq!(give(&server, &tab, &asked, "operator", &one).await?, 204);
    titled(&server, "one c.txt:text/plain:third").await?;
    // The removal of the frame above takes the inner frame's picker with it.
    let mut seen = vec![asked["id"].clone()];
    let asked = offer(&server, &mut viewer, 20, &mut seen).await?;
    remove_frame(&server, &mut viewer).await?;
    closed(&mut viewer, &asked).await?;
    server.stop().await
}

#[tokio::test]
async fn what_the_person_copies_or_cuts_in_a_frame_of_another_site_is_theirs() -> anyhow::Result<()>
{
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let sites = sites().await?;
    let server = Server::start(Some(&browser)).await?;
    for address in [&sites.page, &sites.nested] {
        let (tab, mut viewer) = held(&server, address).await?;
        let mut watcher = server.watch(&tab, "reader").await?;
        let copied = |said: &Value| said["type"] == "clipboard";

        // Three clicks select the paragraph.
        caught_up(&mut viewer).await?;
        for count in 1..=3 {
            for action in ["down", "up"] {
                viewer
                    .send(json!({
                        "type": "mouse", "action": action, "x": 30, "y": 210,
                        "button": "left", "buttons": u32::from(action == "down"),
                        "clickCount": count, "modifiers": 0,
                    }))
                    .await?;
            }
        }
        key(&mut viewer, "c", "KeyC", 2).await?;
        let said = viewer.until_said(copied).await;
        let said = said.with_context(|| format!("no copy from {address}"))?;
        assert_eq!(
            said["text"].as_str().map(str::trim),
            Some("words in the frame")
        );

        click(&mut viewer, 170).await?;
        key(&mut viewer, "a", "KeyA", 4).await?;
        key(&mut viewer, "x", "KeyX", 2).await?;
        viewer
            .until_said(|said| copied(said) && said["text"] == "cut out of the frame")
            .await
            .with_context(|| format!("no cut from {address}"))?;
        titled(&server, "field []").await?;

        // A watcher's clipboard is left alone: it has had every message up to
        // the news that the tab is free.
        viewer.send(json!({ "type": "releaseControl" })).await?;
        watcher
            .until_said(|said| said["type"] == "control" && said["controller"] == "unclaimed")
            .await?;
        assert!(!watcher.said.iter().any(copied), "{:?}", watcher.said);
        drop((viewer, watcher));
        server
            .call("preview.close", json!({ "threadId": "t1", "tabId": tab }))
            .await
            .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    }
    server.stop().await
}

#[tokio::test]
async fn an_agent_answers_the_picker_of_a_frame_of_another_site() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let sites = sites().await?;
    let world = World::start(&browser).await?;
    let agents = &world.agents;
    let done = |result: Result<Value, _>| result.map_err(|error| anyhow::anyhow!("{error:?}"));
    let act =
        async |operation: Operation, input: Value| agents.call("one", operation, input, None).await;
    // The frames of these pages do have sessions of their own.
    done(act(Operation::Open, json!({ "url": sites.nested })).await)?;
    until_apart(&world, 2).await?;
    done(act(Operation::Navigate, json!({ "url": sites.page })).await)?;
    until_apart(&world, 1).await?;
    tokio::time::timeout(PATIENCE, async {
        while !done(agents.value("document.title").await)?
            .to_string()
            .contains("ready b/frame")
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        anyhow::Ok(())
    })
    .await??;
    // An agent has the place from a picture. Before the frame is in one, a click
    // there goes to the page below it.
    done(act(Operation::Snapshot, json!({})).await)?;
    done(act(Operation::Click, json!({ "x": 100, "y": 20 })).await)?;
    let open = tokio::time::timeout(PATIENCE, async {
        loop {
            let status = done(agents.status().await)?;
            if status["fileChooser"].is_object() {
                return anyhow::Ok(status["fileChooser"].clone());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await??;
    assert_eq!(open, json!({ "multiple": false, "accept": ".txt" }));
    let given = world.home.path().join("given.txt");
    std::fs::write(&given, "given")?;
    done(act(Operation::Upload, json!({ "paths": [given] })).await)?;
    tokio::time::timeout(PATIENCE, async {
        while !done(agents.value("document.title").await)?
            .to_string()
            .contains("one given.txt:text/plain:given")
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        anyhow::Ok(())
    })
    .await??;
    world.server.shutdown().await;
    Ok(())
}
