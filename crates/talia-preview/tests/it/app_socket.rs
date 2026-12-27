//! Who may be the app that draws the tabs: a process of the server's user on
//! the server's computer, with a sign-in that may operate the preview.

use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;

use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::net::UnixStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::{Error, Message};

use crate::support::{PATIENCE, Server, app_page};

const PATH: &str = "/api/preview/app";

fn socket(server: &Server) -> PathBuf {
    server.home.path().join("userdata/preview-app.sock")
}

fn status(error: Error) -> u16 {
    match error {
        Error::Http(response) => response.status().as_u16(),
        other => panic!("no answer: {other}"),
    }
}

/// Comes as the app does, with the sign-in of `who`.
async fn come(server: &Server, who: &str) -> Result<WebSocketStream<UnixStream>, u16> {
    let stream = UnixStream::connect(socket(server))
        .await
        .unwrap_or_else(|error| panic!("no socket: {error}"));
    let url = format!("ws://localhost{PATH}?wsTicket={who}");
    let came = tokio_tungstenite::client_async(url, stream).await;
    came.map(|(socket, _)| socket).map_err(status)
}

/// Comes again until the last app is seen to have left.
async fn come_after(server: &Server) -> anyhow::Result<WebSocketStream<UnixStream>> {
    let coming = async {
        loop {
            match come(server, "operator").await {
                Ok(app) => return app,
                Err(status) => assert_eq!(status, 409),
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };
    Ok(tokio::time::timeout(PATIENCE, coming).await?)
}

#[tokio::test]
async fn only_a_signed_in_app_on_this_computer_is_taken_in() -> anyhow::Result<()> {
    let server = Server::start(None).await?;
    let mode = std::fs::symlink_metadata(socket(&server))?
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    let state = std::fs::metadata(server.home.path().join("userdata"))?;
    assert_eq!(state.permissions().mode() & 0o777, 0o700);

    assert_eq!(come(&server, "nobody").await.err(), Some(401));
    assert_eq!(come(&server, "reader").await.err(), Some(403));
    // The server's port is 127.0.0.1's, and proves nothing.
    let url = format!("ws://{}{PATH}?wsTicket=operator", server.address);
    let by_port = tokio_tungstenite::connect_async(url).await;
    assert_eq!(by_port.map(drop).map_err(status), Err(403));
    // Nothing else of the server is reached through the socket.
    let stream = UnixStream::connect(socket(&server)).await?;
    let url = "ws://localhost/api/preview/tunnel?port=1&wsTicket=operator";
    let other = tokio_tungstenite::client_async(url, stream).await;
    assert_eq!(other.map(drop).map_err(status), Err(404));

    let app = come(&server, "operator").await.expect("the app");
    assert_eq!(come(&server, "operator").await.err(), Some(409));
    // One that leaves makes room, and so does one whose sign-in is taken back.
    drop(app);
    let mut app = come_after(&server).await?;
    for open in server.open.lock().expect("the sockets").iter() {
        open.cancel();
    }
    let ended = tokio::time::timeout(PATIENCE, async {
        while let Some(Ok(_)) = app.next().await {}
    });
    ended.await?;
    let mut app = come_after(&server).await?;
    app.send(Message::text("{ not json")).await?;
    let mut app = come_after(&server).await?;

    let path = socket(&server);
    server.stop().await?;
    let ended = tokio::time::timeout(PATIENCE, async {
        while let Some(Ok(_)) = app.next().await {}
        while path.exists() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    });
    ended.await?;
    Ok(())
}

#[tokio::test]
async fn a_socket_left_behind_is_made_anew() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let state = home.path().join("userdata");
    std::fs::create_dir(&state)?;
    // The file stays when its listener goes.
    drop(std::os::unix::net::UnixListener::bind(
        state.join("preview-app.sock"),
    )?);
    let server = Server::start_in(home, None).await?;
    assert!(come(&server, "operator").await.is_ok());
    server.stop().await
}

#[tokio::test]
async fn a_tab_the_app_draws_is_driven_through_it() -> anyhow::Result<()> {
    let server = Server::start(None).await?;
    let mut app = come(&server, "operator").await.expect("the app");
    let tab = server.open_tab("http://localhost:5173/").await?;
    let said = json!({ "type": "attached", "threadId": "t1", "tabId": tab });
    app.send(Message::text(said.to_string())).await?;
    let app = tokio::spawn(async move {
        while let Some(Ok(message)) = app.next().await {
            let Message::Text(text) = message else {
                continue;
            };
            let mut message: Value = serde_json::from_str(&text)?;
            if message["type"] != "cdp" {
                continue;
            }
            let asked = message["message"].as_str().unwrap_or_default();
            // None of these is asked of a page that is the app's own, and its pickers are the
            // person's while no agent acts.
            for never in [
                "Target.closeTarget",
                "Emulation.setDeviceMetrics",
                "Page.setInterceptFileChooserDialog",
                "Browser.",
            ] {
                let is_download = asked.contains("Browser.setDownloadBehavior");
                anyhow::ensure!(is_download || !asked.contains(never), "asked for {asked}");
            }
            message["message"] = app_page(asked)?.1.into();
            app.send(Message::text(message.to_string())).await?;
        }
        anyhow::Ok(())
    });
    let shown = server
        .until(|tab| tab["navStatus"]["_tag"] == "Success")
        .await?;
    assert_eq!(shown["navStatus"]["title"], "In the app");
    assert_eq!(shown["navStatus"]["url"], "http://localhost:5173/");
    assert!(shown.get("headless").is_none(), "{shown}");
    server.stop().await?;
    tokio::time::timeout(PATIENCE, app).await??
}
