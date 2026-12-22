//! Pages and browsers end when their tabs do, however they end. These count
//! the browser's processes, so they need Linux and Playwright's headless shell.

use serde_json::{Value, json};
use tokio::io::AsyncWriteExt as _;

use crate::support::{PATIENCE, Server, Viewer, installed_browser, processes_under, site};

/// Waits until `done` says so.
async fn until<T>(what: &str, mut done: impl AsyncFnMut() -> Option<T>) -> anyhow::Result<T> {
    tokio::time::timeout(PATIENCE, async {
        loop {
            if let Some(found) = done().await {
                return found;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .map_err(|_| anyhow::anyhow!("never: {what}"))
}

async fn tabs(server: &Server) -> Vec<Value> {
    let list = server
        .call("preview.list", json!({ "threadId": "t1" }))
        .await
        .unwrap_or_default();
    list["sessions"].as_array().cloned().unwrap_or_default()
}

async fn close(server: &Server, tab: &str) -> anyhow::Result<()> {
    server
        .call("preview.close", json!({ "threadId": "t1", "tabId": tab }))
        .await
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    Ok(())
}

async fn no_processes(server: &Server) -> anyhow::Result<()> {
    until("the browser ends", async || {
        processes_under(server.home.path()).is_empty().then_some(())
    })
    .await
}

/// Stops the server, which ends the browsers it kept for its profiles.
async fn stop_leaving_nothing(server: Server) -> anyhow::Result<()> {
    let home = server.home.path().to_owned();
    server.stop().await?;
    until("the browsers end", async || {
        processes_under(&home).is_empty().then_some(())
    })
    .await
}

fn skipped() -> anyhow::Result<()> {
    eprintln!("skipped: no headless browser in Playwright's cache, or no /proc");
    Ok(())
}

fn browser() -> Option<std::path::PathBuf> {
    installed_browser().filter(|_| cfg!(target_os = "linux"))
}

#[tokio::test]
async fn a_tab_closed_while_its_browser_starts_leaves_nothing() -> anyhow::Result<()> {
    let Some(browser) = browser() else {
        return skipped();
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    let open = json!({
        "threadId": "t1", "url": site, "runtime": "server", "profileId": "incognito",
    });
    let opened = server
        .call("preview.open", open)
        .await
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let tab = opened["tabId"].as_str().unwrap_or_default().to_owned();
    until("the browser starts", async || {
        (!processes_under(server.home.path()).is_empty()).then_some(())
    })
    .await?;
    close(&server, &tab).await?;
    no_processes(&server).await?;
    server.stop().await
}

#[tokio::test]
async fn a_browser_that_dies_takes_its_tabs_and_the_next_one_lives() -> anyhow::Result<()> {
    let Some(browser) = browser() else {
        return skipped();
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    server.open_tab(&site).await?;
    server
        .until(|tab| tab["navStatus"]["_tag"] == "Success")
        .await?;
    let pids = processes_under(server.home.path());
    // The browser itself, which is this process's child.
    let own = std::process::id().to_string();
    let leader = pids
        .iter()
        .find(|pid| parent(**pid).as_deref() == Some(own.as_str()))
        .map(|pid| std::path::PathBuf::from(format!("/proc/{pid}")))
        .ok_or_else(|| anyhow::anyhow!("no browser of this process"))?;
    let killed = std::process::Command::new("kill")
        .arg("-9")
        .args(pids.iter().map(u32::to_string))
        .status()?;
    anyhow::ensure!(!pids.is_empty(), "no browser to kill");
    // Some of them may have ended on their own by now.
    let _ = killed;
    until("the tab closes", async || {
        tabs(&server).await.is_empty().then_some(())
    })
    .await?;
    // Not left a zombie until somebody opens a tab of the profile again.
    until("the dead browser is reaped", async || {
        (!leader.exists()).then_some(())
    })
    .await?;

    let next = server.open_tab(&site).await?;
    server
        .until(|tab| tab["navStatus"]["_tag"] == "Success")
        .await?;
    close(&server, &next).await?;
    stop_leaving_nothing(server).await
}

/// Presses the mouse at a point of the page.
async fn click(viewer: &mut Viewer, x: u32, y: u32) -> anyhow::Result<()> {
    for action in ["down", "up"] {
        viewer
            .send(json!({ "type": "mouse", "action": action, "x": x, "y": y, "button": "left" }))
            .await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_popup_becomes_a_tab_and_one_that_closes_goes() -> anyhow::Result<()> {
    let Some(browser) = browser() else {
        return skipped();
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    let opener = server.open_tab(&format!("{site}opener")).await?;
    server
        .until(|tab| tab["navStatus"]["_tag"] == "Success")
        .await?;
    let mut viewer = server.watch(&opener, "operator").await?;
    viewer
        .until_said(|said| said["type"] == "control" && said["controller"] == "you")
        .await?;

    click(&mut viewer, 20, 20).await?;
    let said = viewer.until_said(|said| said["type"] == "popup").await?;
    let popup = said["tabId"].as_str().unwrap_or_default().to_owned();
    let second = until("the popup loads", async || {
        tabs(&server)
            .await
            .into_iter()
            .find(|tab| tab["tabId"] == popup.as_str() && tab["navStatus"]["title"] == "second")
    })
    .await?;
    assert_eq!(second["openerTabId"], opener.as_str());

    click(&mut viewer, 20, 130).await?;
    until("a third tab opens", async || {
        (tabs(&server).await.len() == 3).then_some(())
    })
    .await?;
    until("it closes itself", async || {
        (tabs(&server).await.len() == 2).then_some(())
    })
    .await?;

    close(&server, &opener).await?;
    close(&server, &popup).await?;
    stop_leaving_nothing(server).await
}

#[tokio::test]
async fn a_viewer_that_leaves_while_attaching_holds_nothing() -> anyhow::Result<()> {
    let Some(browser) = browser() else {
        return skipped();
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    let tab = server.open_tab(&site).await?;
    server
        .until(|tab| tab["navStatus"]["_tag"] == "Success")
        .await?;
    // Asks for the socket and is gone before the answer.
    for _ in 0..5 {
        let mut gone = tokio::net::TcpStream::connect(server.address).await?;
        let request = format!(
            "GET /api/preview-stream/ws?threadId=t1&tabId={tab}&wsTicket=operator HTTP/1.1\r\n\
             Host: localhost\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
             Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
        );
        gone.write_all(request.as_bytes()).await?;
        gone.flush().await?;
        drop(gone);
    }
    let mut viewer = server.watch(&tab, "operator").await?;
    viewer
        .until_said(|said| said["type"] == "control" && said["controller"] != "another-viewer")
        .await?;
    server.stop().await
}

#[tokio::test]
async fn a_page_opened_without_an_opener_is_a_tab_too() -> anyhow::Result<()> {
    let Some(browser) = browser() else {
        return skipped();
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    let opener = server.open_tab(&format!("{site}opener")).await?;
    server
        .until(|tab| tab["navStatus"]["_tag"] == "Success")
        .await?;
    let mut viewer = server.watch(&opener, "operator").await?;
    viewer
        .until_said(|said| said["type"] == "control" && said["controller"] == "you")
        .await?;
    // `window.open` with `noopener`, then a link with `rel=noreferrer`.
    for (count, y) in [(2, 180), (3, 230)] {
        click(&mut viewer, 20, y).await?;
        let found = until("the page becomes a tab", async || {
            let tabs = tabs(&server).await;
            (tabs.len() == count && tabs.iter().all(|tab| tab["navStatus"]["_tag"] == "Success"))
                .then_some(tabs)
        })
        .await?;
        assert_eq!(
            found[count - 1]["openerTabId"],
            opener.as_str(),
            "{found:?}"
        );
    }
    let ids: Vec<String> = tabs(&server)
        .await
        .iter()
        .filter_map(|tab| tab["tabId"].as_str().map(str::to_owned))
        .collect();
    for tab in ids {
        close(&server, &tab).await?;
    }
    stop_leaving_nothing(server).await
}

/// A page whose title is the cookie it was sent, and which leaves one.
async fn remembering() -> anyhow::Result<String> {
    use axum::http::{HeaderMap, header};

    let page = |sent: HeaderMap| async move {
        let cookie = sent.get(header::COOKIE);
        let cookie = cookie.and_then(|cookie| cookie.to_str().ok());
        let body = format!("<title>{}</title>", cookie.unwrap_or("none"));
        let headers = [
            (header::CONTENT_TYPE, "text/html"),
            (header::SET_COOKIE, "kept=1"),
        ];
        (headers, body)
    };
    let router = axum::Router::new().route("/", axum::routing::get(page));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = format!("http://{}/", listener.local_addr()?);
    tokio::spawn(async move { axum::serve(listener, router).await });
    Ok(address)
}

#[tokio::test]
async fn a_cleared_profile_loses_its_tabs_and_its_cookies() -> anyhow::Result<()> {
    let Some(browser) = browser() else {
        return skipped();
    };
    let site = remembering().await?;
    let server = Server::start(Some(&browser)).await?;
    let titled = |title: &'static str| move |tab: &Value| tab["navStatus"]["title"] == title;
    let first = server.open_tab(&site).await?;
    server.until(titled("none")).await?;
    // A cookie that lasts a session outlives the profile's last tab.
    close(&server, &first).await?;
    server.open_tab(&site).await?;
    server.until(titled("kept=1")).await?;

    let clear = async |profile: &str| {
        server
            .call("preview.clearProfile", json!({ "profileId": profile }))
            .await
    };
    // Neither keeps anything here.
    for profile in ["incognito", "never-used"] {
        clear(profile)
            .await
            .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    }
    assert_eq!(tabs(&server).await.len(), 1);
    assert!(clear("a\u{1}b").await.is_err());

    clear("default")
        .await
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    until("its tabs close", async || {
        tabs(&server).await.is_empty().then_some(())
    })
    .await?;
    no_processes(&server).await?;
    let kept = server
        .home
        .path()
        .join("userdata/server-browser/profiles/default");
    assert!(!kept.exists());

    server.open_tab(&site).await?;
    server.until(titled("none")).await?;
    server.stop().await
}

/// A socket that closes takes its call along, wherever it is.
#[tokio::test]
async fn a_clear_whose_caller_goes_away_still_deletes_the_profile() -> anyhow::Result<()> {
    let Some(browser) = browser() else {
        return skipped();
    };
    let site = remembering().await?;
    let server = Server::start(Some(&browser)).await?;
    let titled = |title: &'static str| move |tab: &Value| tab["navStatus"]["title"] == title;
    server.open_tab(&site).await?;
    server.until(titled("none")).await?;
    let kept = server
        .home
        .path()
        .join("userdata/server-browser/profiles/default");
    assert!(kept.exists());

    {
        let clear = server.call("preview.clearProfile", json!({ "profileId": "default" }));
        tokio::pin!(clear);
        // Given up at its first wait, which is for the browser to close.
        assert!(futures_util::poll!(clear.as_mut()).is_pending());
    }
    until("the profile is deleted", async || {
        (!kept.exists()).then_some(())
    })
    .await?;
    until("its tabs close", async || {
        tabs(&server).await.is_empty().then_some(())
    })
    .await?;
    no_processes(&server).await?;
    server.open_tab(&site).await?;
    server.until(titled("none")).await?;
    server.stop().await
}

/// Downloads are not built: the tab says that its address did not load.
#[tokio::test]
async fn an_address_that_is_a_download_is_a_failed_load() -> anyhow::Result<()> {
    let Some(browser) = browser() else {
        return skipped();
    };
    let file = || async {
        let kept = (
            axum::http::header::CONTENT_DISPOSITION,
            "attachment; filename=a.txt",
        );
        ([kept], "kept")
    };
    let router = axum::Router::new().route("/", axum::routing::get(file));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = format!("http://{}/", listener.local_addr()?);
    tokio::spawn(async move { axum::serve(listener, router).await });
    let server = Server::start(Some(&browser)).await?;
    server.open_tab(&address).await?;
    let failed = server
        .until(|tab| tab["navStatus"]["_tag"] == "LoadFailed")
        .await?;
    assert_eq!(failed["navStatus"]["code"], -3);
    assert_eq!(failed["navStatus"]["description"], "ERR_ABORTED");
    assert_eq!(failed["navStatus"]["url"], address);
    server.stop().await
}

/// A field of `/proc/<pid>/stat` after the name: state, parent, group, ...
fn stat(pid: u32, field: usize) -> Option<String> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, after) = stat.rsplit_once(')')?;
    after.split_whitespace().nth(field).map(str::to_owned)
}

fn parent(pid: u32) -> Option<String> {
    stat(pid, 1)
}

/// The renderers of the browsers under `home`: they are in their browser's
/// process group.
fn renderers(home: &std::path::Path) -> anyhow::Result<Vec<u32>> {
    let group = |pid: u32| stat(pid, 2);
    let groups: Vec<String> = processes_under(home)
        .into_iter()
        .filter_map(group)
        .collect();
    let mut found = Vec::new();
    for entry in std::fs::read_dir("/proc")? {
        let Ok(pid) = entry?.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let line = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        if String::from_utf8_lossy(&line).contains("--type=renderer")
            && group(pid).is_some_and(|group| groups.contains(&group))
        {
            found.push(pid);
        }
    }
    anyhow::ensure!(!found.is_empty(), "no renderer was found");
    Ok(found)
}

#[tokio::test]
async fn a_crashed_page_says_so_and_its_tab_gets_a_new_one() -> anyhow::Result<()> {
    let Some(browser) = browser() else {
        return skipped();
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    let tab = server.open_tab(&site).await?;
    server
        .until(|tab| tab["navStatus"]["title"] == "first")
        .await?;
    let mut viewer = server.watch(&tab, "operator").await?;
    viewer.until_pictures(1).await?;
    // The renderer, as when it runs out of memory.
    for pid in renderers(server.home.path())? {
        let killed = std::process::Command::new("kill")
            .args(["-KILL", &pid.to_string()])
            .status()?;
        assert!(killed.success());
    }
    assert_eq!(viewer.until_closed().await?.0, 1012);
    let crashed = server.tab().await?;
    assert_eq!(crashed["tabId"], tab.as_str());
    assert_eq!(crashed["navStatus"]["_tag"], "LoadFailed");
    assert_eq!(crashed["navStatus"]["description"], "Page crashed");
    assert_eq!(crashed["navStatus"]["code"], -2);
    assert_eq!(crashed["navStatus"]["url"], site.as_str());

    // The web app joins again; its reload loads the address.
    let mut viewer = server.watch(&tab, "operator").await?;
    viewer.until_pictures(1).await?;
    assert_eq!(server.tab().await?["navStatus"]["_tag"], "LoadFailed");
    viewer.send(json!({ "type": "reload" })).await?;
    server
        .until(|tab| tab["navStatus"]["title"] == "first")
        .await?;
    server.stop().await
}
