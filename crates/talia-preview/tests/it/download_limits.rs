//! What stops a download, whose it is when its frame or window will not last,
//! and what is left of one on disk.

use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE};
use axum::response::{Html, IntoResponse as _};
use axum::routing::get;
use futures_util::{StreamExt as _, stream};
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};

use crate::support::{PATIENCE, Server, installed_browser, processes_under};

const ATTACHED: &str = "attachment; filename=kept.bin";

/// Tells that the request it was in was given up.
struct Dropped(mpsc::UnboundedSender<()>);

impl Drop for Dropped {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

struct Site {
    address: String,
    /// Lets `/held` send its end.
    release: Arc<Notify>,
    /// Told each time a browser gives up on `/never`.
    given_up: mpsc::UnboundedReceiver<()>,
}

fn piece() -> Result<Bytes, Infallible> {
    Ok(Bytes::from(vec![b'x'; 8192]))
}

fn page(html: &'static str) -> axum::routing::MethodRouter {
    get(move || async move { Html(html) })
}

async fn site() -> anyhow::Result<Site> {
    let release = Arc::new(Notify::new());
    let (dropped, given_up) = mpsc::unbounded_channel();
    let file = |body: Body| {
        let headers = [
            (CONTENT_DISPOSITION, ATTACHED),
            (CONTENT_TYPE, "application/octet-stream"),
        ];
        (headers, body).into_response()
    };
    let held = {
        let release = Arc::clone(&release);
        get(move || {
            let release = Arc::clone(&release);
            async move {
                let end = stream::once(async move {
                    release.notified().await;
                    piece()
                });
                file(Body::from_stream(
                    stream::once(async { piece() }).chain(end),
                ))
            }
        })
    };
    let router = Router::new()
        .route(
            "/endless",
            get(move || async move {
                let body = stream::once(async { piece() }).chain(stream::pending());
                file(Body::from_stream(body))
            }),
        )
        .route(
            "/huge",
            get(move || async move {
                let body = stream::once(async { piece() }).chain(stream::pending());
                let mut response = file(Body::from_stream(body));
                let length = axum::http::HeaderValue::from_static("2000000000");
                response.headers_mut().insert(CONTENT_LENGTH, length);
                response
            }),
        )
        .route("/held", held)
        .route(
            "/never",
            get(move || {
                let guard = Dropped(dropped.clone());
                async move {
                    std::future::pending::<()>().await;
                    drop(guard);
                }
            }),
        )
        .route(
            "/frame-that-goes",
            page(
                "<!doctype html><title>frame</title><iframe src='/held'></iframe><script>\
                 setTimeout(() => { document.querySelector('iframe').remove(); \
                 document.title = 'removed'; }, 700)</script>",
            ),
        )
        .route(
            "/frame",
            page("<!doctype html><title>frame</title><iframe src='/held'></iframe>"),
        )
        .route(
            "/written-window",
            page(
                "<!doctype html><title>written</title><script>\
                 for (let n = 0; n < 3; n++) { const w = window.open(''); \
                 w.location = '/held?' + n; }</script>",
            ),
        )
        .route(
            "/alert",
            page("<!doctype html><title>alert</title><script>setTimeout(alert, 50)</script>"),
        )
        .route(
            "/slow-window",
            page("<!doctype html><title>slow</title><script>window.open('/never')</script>"),
        )
        .route(
            "/data",
            page(
                "<!doctype html><title>data</title>\
                 <a download='d.txt' href='data:text/plain,a-secret-of-the-page'>d</a>\
                 <script>document.querySelector('a').click()</script>",
            ),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = format!("http://{}", listener.local_addr()?);
    tokio::spawn(async move { axum::serve(listener, router).await });
    Ok(Site {
        address,
        release,
        given_up,
    })
}

fn root(server: &Server) -> PathBuf {
    server.home.path().join("userdata/server-browser/downloads")
}

fn entries(path: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(path)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .collect()
}

/// What the browser is writing.
fn incoming(server: &Server) -> Vec<PathBuf> {
    entries(&root(server).join("incoming"))
}

/// What tabs hold.
fn kept(server: &Server) -> Vec<PathBuf> {
    entries(&root(server))
        .into_iter()
        .filter(|directory| !directory.ends_with("incoming"))
        .flat_map(|directory| entries(&directory))
        .collect()
}

async fn until(what: &str, holds: impl Fn() -> bool) -> anyhow::Result<()> {
    tokio::time::timeout(PATIENCE, async {
        while !holds() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .map_err(|_| anyhow::anyhow!("waited in vain: {what}"))
}

async fn listed(server: &Server) -> anyhow::Result<Vec<Value>> {
    let list = server
        .call("preview.list", json!({ "threadId": "t1" }))
        .await
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    Ok(list["sessions"].as_array().cloned().unwrap_or_default())
}

async fn close(server: &Server, tab: &str) -> anyhow::Result<()> {
    server
        .call("preview.close", json!({ "threadId": "t1", "tabId": tab }))
        .await
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    Ok(())
}

/// A server and a site, unless there is no browser to drive.
async fn both() -> anyhow::Result<Option<(Server, Site)>> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(None);
    };
    Ok(Some((Server::start(Some(&browser)).await?, site().await?)))
}

#[tokio::test]
async fn a_download_said_to_be_too_large_is_stopped() -> anyhow::Result<()> {
    let Some((server, site)) = both().await? else {
        return Ok(());
    };
    server.open_tab(&format!("{}/huge", site.address)).await?;
    let failed = server
        .until(|tab| tab["navStatus"]["_tag"] == "LoadFailed")
        .await?;
    assert_eq!(failed["navStatus"]["download"], Value::Null, "{failed}");
    until("the file goes", || incoming(&server).is_empty()).await?;
    assert_eq!(kept(&server), Vec::<PathBuf>::new());
    server.stop().await
}

#[tokio::test]
async fn closing_a_tab_stops_what_it_downloads() -> anyhow::Result<()> {
    let Some((server, site)) = both().await? else {
        return Ok(());
    };
    let tab = server
        .open_tab(&format!("{}/endless", site.address))
        .await?;
    until("the download begins", || !incoming(&server).is_empty()).await?;
    close(&server, &tab).await?;
    until("the download stops", || incoming(&server).is_empty()).await?;
    server.stop().await
}

#[tokio::test]
async fn nothing_is_left_of_what_a_browser_that_died_was_downloading() -> anyhow::Result<()> {
    let Some((server, site)) = both().await? else {
        return Ok(());
    };
    server
        .open_tab(&format!("{}/endless", site.address))
        .await?;
    until("the download begins", || !incoming(&server).is_empty()).await?;
    let pids = processes_under(server.home.path());
    anyhow::ensure!(!pids.is_empty(), "no browser to kill");
    // Some of them may end on their own meanwhile.
    let _ = std::process::Command::new("kill")
        .arg("-9")
        .args(pids.iter().map(u32::to_string))
        .status()?;
    until("the file goes", || incoming(&server).is_empty()).await?;
    server.stop().await
}

#[tokio::test]
async fn a_restarted_server_removes_the_previous_runs_downloads() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let browser_dir = home.path().join("userdata/server-browser");
    for file in ["downloads/a-tab/old.pdf", "profiles/default/Cookies"] {
        let path = browser_dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap_or(&browser_dir))?;
        std::fs::write(path, "kept")?;
    }
    let server = Server::start_in(home, None).await?;
    until("the old downloads go", || !root(&server).exists()).await?;
    let profile = server
        .home
        .path()
        .join("userdata/server-browser/profiles/default/Cookies");
    assert!(profile.exists());
    server.stop().await
}

#[tokio::test]
async fn a_frame_removed_before_its_download_ends_does_not_lose_it() -> anyhow::Result<()> {
    let Some((server, site)) = both().await? else {
        return Ok(());
    };
    server
        .open_tab(&format!("{}/frame-that-goes", site.address))
        .await?;
    server
        .until(|tab| tab["navStatus"]["title"] == "removed")
        .await?;
    site.release.notify_one();
    until("the file is kept", || kept(&server).len() == 1).await?;
    server.stop().await
}

#[tokio::test]
async fn a_page_behind_an_alert_holds_up_no_other_tabs_download() -> anyhow::Result<()> {
    let Some((server, site)) = both().await? else {
        return Ok(());
    };
    let first = server.open_tab(&format!("{}/alert", site.address)).await?;
    let mut alerted = server.watch(&first, "operator").await?;
    alerted
        .until_said(|said| said["dialog"]["type"] == "alert")
        .await?;
    // One who joins while it shows is told of it, so can answer it.
    let mut late = server.watch(&first, "operator").await?;
    late.until_said(|said| said["dialog"]["type"] == "alert")
        .await?;
    server.open_tab(&format!("{}/frame", site.address)).await?;
    until("the download begins", || !incoming(&server).is_empty()).await?;
    site.release.notify_one();
    until("the file is kept", || kept(&server).len() == 1).await?;
    server.stop().await
}

/// `window.open('')` and then an address: the window has one at once, and its
/// tab may not be there when the download begins.
#[tokio::test]
async fn files_of_windows_a_script_opens_and_sends_on_are_kept() -> anyhow::Result<()> {
    let Some((server, site)) = both().await? else {
        return Ok(());
    };
    server
        .open_tab(&format!("{}/written-window", site.address))
        .await?;
    until("the downloads begin", || incoming(&server).len() == 3).await?;
    site.release.notify_waiters();
    until("the files are kept", || kept(&server).len() == 3).await?;
    server.stop().await
}

#[tokio::test]
async fn a_window_that_shows_nothing_closes_with_its_openers_tab() -> anyhow::Result<()> {
    let Some((server, mut site)) = both().await? else {
        return Ok(());
    };
    let tab = server
        .open_tab(&format!("{}/slow-window", site.address))
        .await?;
    server
        .until(|tab| tab["navStatus"]["title"] == "slow")
        .await?;
    assert_eq!(listed(&server).await?.len(), 1);
    close(&server, &tab).await?;
    tokio::time::timeout(PATIENCE, site.given_up.recv())
        .await?
        .ok_or_else(|| anyhow::anyhow!("no window was closed"))?;
    server.stop().await
}

#[tokio::test]
async fn a_data_address_is_not_kept_with_its_contents() -> anyhow::Result<()> {
    let Some((server, site)) = both().await? else {
        return Ok(());
    };
    let tab = server.open_tab(&format!("{}/data", site.address)).await?;
    until("the file is kept", || kept(&server).len() == 1).await?;
    let path = kept(&server).pop().unwrap_or_default();
    assert_eq!(std::fs::read_to_string(path)?, "a-secret-of-the-page");
    close(&server, &tab).await?;
    server.stop().await
}
