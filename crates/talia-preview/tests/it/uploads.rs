//! The files a page asks for: the person is asked when they hold the tab, and
//! what they or the agent give reaches the page.

use axum::Router;
use axum::http::header::CONTENT_TYPE;
use axum::response::Html;
use axum::routing::get;
use http_body_util::{BodyExt as _, Full};
use hyper::body::Bytes;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use serde_json::{Value, json};
use talia_preview::tools::broker::Operation;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use crate::agent::World;
use crate::support::{Server, Viewer, installed_browser};

/// Buttons over the file inputs they stand for, the last a folder's; the
/// page's title says what an input was given.
async fn site() -> anyhow::Result<String> {
    const PAGE: &str = "<!doctype html><title>pick</title>\
        <style>button { position: fixed; left: 0; width: 200px; height: 100px }\
          input { display: none }</style>\
        <input id=one type=file accept='.txt'><input id=many type=file multiple>\
        <input id=folder type=file webkitdirectory>\
        <button style='top:0' onclick='one.click()'>one</button>\
        <button style='top:100px' onclick='many.click()'>many</button>\
        <button style='top:200px' onclick='folder.click()'>folder</button>\
        <script>\
          for (const input of [one, many]) input.onchange = async () => {\
            const told = [];\
            for (const file of input.files)\
              told.push(file.name + ':' + file.type + ':' + await file.text());\
            document.title = input.id + ' ' + told.join(',');\
          };\
        </script>";
    let router = Router::new().route("/", get(|| async { Html(PAGE) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = format!("http://{}/", listener.local_addr()?);
    tokio::spawn(async move { axum::serve(listener, router).await });
    Ok(address)
}

async fn click(viewer: &mut Viewer, y: u32) -> anyhow::Result<()> {
    for action in ["down", "up"] {
        viewer
            .send(json!({
                "type": "mouse", "action": action, "x": 100, "y": y,
                "button": "left", "buttons": u32::from(action == "down"),
                "clickCount": 1, "modifiers": 0,
            }))
            .await?;
    }
    Ok(())
}

/// Clicks the button at `y` and takes the offer of its picker.
async fn offer(viewer: &mut Viewer, y: u32, seen: &mut Vec<Value>) -> anyhow::Result<Value> {
    click(viewer, y).await?;
    let offered = viewer
        .until_said(|said| said["type"] == "fileChooser" && !seen.contains(&said["id"]))
        .await?;
    seen.push(offered["id"].clone());
    Ok(offered)
}

/// A `multipart/form-data` body of files: name, type and content.
fn form(files: &[(&str, &str, &str)]) -> String {
    let mut body = String::new();
    for (name, mime_type, content) in files {
        body.push_str(&format!(
            "--edge\r\nContent-Disposition: form-data; name=\"files\"; filename=\"{name}\"\r\n\
             Content-Type: {mime_type}\r\n\r\n{content}\r\n"
        ));
    }
    body.push_str("--edge--\r\n");
    body
}

async fn send(
    server: &Server,
    method: &str,
    query: &str,
    body: String,
) -> anyhow::Result<(u16, String)> {
    let request = hyper::Request::builder()
        .method(method)
        .uri(format!(
            "http://{}/api/preview-stream/upload?{query}",
            server.address
        ))
        .header(CONTENT_TYPE, "multipart/form-data; boundary=edge")
        .body(Full::new(Bytes::from(body)))?;
    let client = Client::builder(TokioExecutor::new()).build_http::<Full<Bytes>>();
    let response = client.request(request).await?;
    let status = response.status().as_u16();
    let body = response.into_body().collect().await?.to_bytes();
    Ok((status, String::from_utf8(body.to_vec())?))
}

#[tokio::test]
async fn the_person_who_holds_the_tab_gives_the_page_its_files() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    let tab = server.open_tab(&site).await?;
    server
        .until(|tab| tab["navStatus"]["title"] == "pick")
        .await?;
    let mut viewer = server.watch(&tab, "operator").await?;
    viewer
        .until_said(|said| said["type"] == "control" && said["controller"] == "you")
        .await?;
    let query = |chooser: &Value, ticket: &str| {
        let chooser = chooser.as_str().unwrap_or_default();
        format!("threadId=t1&tabId={tab}&chooser={chooser}&wsTicket={ticket}")
    };
    let title = |wanted: &'static str| server.until(move |tab| tab["navStatus"]["title"] == wanted);
    let mut seen = Vec::new();

    let asked = offer(&mut viewer, 50, &mut seen).await?;
    assert_eq!(
        asked,
        json!({
            "type": "fileChooser", "id": asked["id"],
            "multiple": false, "accept": ".txt",
        })
    );
    let id = &asked["id"];
    let two = form(&[
        ("a.txt", "text/plain", "first"),
        ("b.json", "application/json", "{}"),
    ]);
    for (ticket, status) in [("nobody", 401), ("reader", 403)] {
        let answered = send(&server, "POST", &query(id, ticket), two.clone()).await?;
        assert_eq!(answered.0, status, "{ticket}: {}", answered.1);
    }
    let get = send(&server, "GET", &query(id, "operator"), String::new()).await?;
    assert_eq!(get, (405, "Method Not Allowed".to_owned()));
    let answered = send(&server, "POST", &query(id, "operator"), two.clone()).await?;
    assert_eq!(answered, (204, String::new()));
    // A picker of one file takes the first.
    title("one a.txt:text/plain:first").await?;
    viewer
        .until_said(|said| said["type"] == "fileChooserClosed" && said["id"] == *id)
        .await?;
    let again = send(&server, "POST", &query(id, "operator"), two.clone()).await?;
    assert_eq!(
        again,
        (409, "The page's file picker is no longer open.".to_owned())
    );

    let asked = offer(&mut viewer, 150, &mut seen).await?;
    assert_eq!(asked["multiple"], true);
    let id = &asked["id"];
    let too_many = form(&[("a", "text/plain", ""); 21]);
    let answered = send(&server, "POST", &query(id, "operator"), too_many).await?;
    assert_eq!(answered.0, 413);
    let answered = send(&server, "POST", &query(id, "operator"), two).await?;
    assert_eq!(answered.0, 204);
    title("many a.txt:text/plain:first,b.json:application/json:{}").await?;

    // No files is a cancel.
    let asked = offer(&mut viewer, 50, &mut seen).await?;
    let answered = send(&server, "POST", &query(&asked["id"], "operator"), form(&[])).await?;
    assert_eq!(answered.0, 204);
    viewer
        .until_said(|said| said["type"] == "fileChooserClosed" && said["id"] == asked["id"])
        .await?;

    // Whoever takes the tab is asked anew, and only they may answer.
    let asked = offer(&mut viewer, 50, &mut seen).await?;
    viewer.send(json!({ "type": "releaseControl" })).await?;
    viewer
        .until_said(|said| said["type"] == "control" && said["controller"] == "unclaimed")
        .await?;
    // A second viewer of a free tab takes it as it arrives.
    let mut second = server.watch(&tab, "operator").await?;
    let anew = second
        .until_said(|said| said["type"] == "fileChooser")
        .await?;
    assert_ne!(anew["id"], asked["id"]);
    viewer
        .until_said(|said| said["type"] == "fileChooserClosed" && said["id"] == asked["id"])
        .await?;
    let one = form(&[("c.txt", "text/plain", "third")]);
    let old = send(
        &server,
        "POST",
        &query(&asked["id"], "operator"),
        one.clone(),
    )
    .await?;
    assert_eq!(old.0, 409);
    let new = send(&server, "POST", &query(&anew["id"], "operator"), one).await?;
    assert_eq!(new.0, 204);
    title("one c.txt:text/plain:third").await?;

    // Another document takes its picker with it.
    seen.push(anew["id"].clone());
    let asked = offer(&mut second, 50, &mut seen).await?;
    let next = format!("{site}?next");
    second
        .send(json!({ "type": "navigate", "url": next }))
        .await?;
    second
        .until_said(|said| said["type"] == "fileChooserClosed" && said["id"] == asked["id"])
        .await?;
    let none = send(&server, "POST", &query(&asked["id"], "operator"), form(&[])).await?;
    assert_eq!(none.0, 409);
    server.stop().await
}

#[tokio::test]
async fn an_agent_answers_the_picker_its_click_opened() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let site = site().await?;
    let world = World::start(&browser).await?;
    let agents = &world.agents;
    let done = |result: Result<Value, _>| result.map_err(|error| anyhow::anyhow!("{error:?}"));
    done(
        agents
            .call("one", Operation::Open, json!({ "url": site }), None)
            .await,
    )?;
    let act =
        async |operation: Operation, input: Value| agents.call("one", operation, input, None).await;
    let first = world.home.path().join("first.txt");
    let second = world.home.path().join("second.txt");
    std::fs::write(&first, "first")?;
    std::fs::write(&second, "second")?;
    let both = json!({ "paths": [first, second] });

    let refused = format!("{:?}", act(Operation::Upload, both.clone()).await);
    assert!(refused.contains("No file picker is open."), "{refused}");

    done(act(Operation::Click, json!({ "locator": "text=one" })).await)?;
    let open = tokio::time::timeout(crate::support::PATIENCE, async {
        loop {
            let status = done(agents.status().await)?;
            if status["fileChooser"].is_object() {
                return anyhow::Ok(status["fileChooser"].clone());
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await??;
    assert_eq!(open, json!({ "multiple": false, "accept": ".txt" }));
    let refused = format!("{:?}", act(Operation::Upload, both).await);
    assert!(
        refused.contains("This file picker accepts one file."),
        "{refused}"
    );
    done(act(Operation::Upload, json!({ "paths": [second] })).await)?;
    let status = done(agents.status().await)?;
    assert_eq!(status["fileChooser"], Value::Null);
    // The page reads the file in its own time.
    tokio::time::timeout(crate::support::PATIENCE, async {
        loop {
            let title = done(agents.value("document.title").await)?.to_string();
            if title.contains("one second.txt:text/plain:second") {
                return anyhow::Ok(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await??;
    world.server.shutdown().await;
    Ok(())
}

/// An upload that says it is longer than what it sends.
async fn begun(server: &Server, query: &str) -> anyhow::Result<TcpStream> {
    let mut socket = TcpStream::connect(server.address).await?;
    let head = format!(
        "POST /api/preview-stream/upload?{query} HTTP/1.1\r\nHost: {}\r\n\
         Content-Type: multipart/form-data; boundary=edge\r\nContent-Length: 1000\r\n\r\n\
         --edge\r\n",
        server.address
    );
    socket.write_all(head.as_bytes()).await?;
    Ok(socket)
}

/// Ends one of those, and waits for the server to be done with it.
async fn broken_off(mut socket: TcpStream) -> anyhow::Result<()> {
    socket.shutdown().await?;
    let mut said = Vec::new();
    socket.read_to_end(&mut said).await?;
    Ok(())
}

#[tokio::test]
async fn an_upload_that_is_not_taken_leaves_the_picker_open() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    let tab = server.open_tab(&site).await?;
    server
        .until(|tab| tab["navStatus"]["title"] == "pick")
        .await?;
    let mut viewer = server.watch(&tab, "operator").await?;
    viewer
        .until_said(|said| said["type"] == "control" && said["controller"] == "you")
        .await?;
    let mut seen = Vec::new();
    let query = |chooser: &Value| {
        let chooser = chooser.as_str().unwrap_or_default();
        format!("threadId=t1&tabId={tab}&chooser={chooser}&wsTicket=operator")
    };
    let small = form(&[("a.txt", "text/plain", "first")]);
    // Not read at all: a reading that would end in 413 if it were.
    let many = form(&[("a", "text/plain", ""); 21]);

    let asked = offer(&mut viewer, 50, &mut seen).await?;
    let to = query(&asked["id"]);
    for (megabytes, more, status) in [(50, 0, 409), (100, 1, 413)] {
        let content = "x".repeat(megabytes * 1024 * 1024 + more);
        let large = form(&[("big.txt", "text/plain", &content)]);
        let answered = send(&server, "POST", &to, large).await?;
        assert_eq!(answered.0, status, "{megabytes} MB: {}", answered.1);
    }
    let slow = [begun(&server, &to).await?, begun(&server, &to).await?];
    tokio::time::timeout(crate::support::PATIENCE, async {
        while send(&server, "POST", &to, many.clone()).await?.0 != 409 {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        anyhow::Ok(())
    })
    .await??;
    for socket in slow {
        broken_off(socket).await?;
    }
    let answered = send(&server, "POST", &to, many).await?;
    assert_eq!(answered.0, 413);
    let answered = send(&server, "POST", &to, small.clone()).await?;
    assert_eq!(answered.0, 204);
    server
        .until(|tab| tab["navStatus"]["title"] == "one a.txt:text/plain:first")
        .await?;

    // A folder picker takes no loose files, and may be cancelled.
    let asked = offer(&mut viewer, 250, &mut seen).await?;
    let to = query(&asked["id"]);
    let answered = send(&server, "POST", &to, small).await?;
    assert_eq!(answered.0, 409);
    let answered = send(&server, "POST", &to, form(&[])).await?;
    assert_eq!(answered.0, 204);
    server.stop().await
}
