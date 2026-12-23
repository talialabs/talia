//! The files pages download: who may fetch one, what the person is told and
//! what stays on disk.

use std::os::unix::fs::PermissionsExt as _;

use axum::Router;
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::response::Html;
use axum::routing::get;
use http_body_util::{BodyExt as _, Empty};
use hyper::body::Bytes;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use serde_json::{Value, json};
use talia_preview::tools::broker::Operation;

use crate::agent::{Agents, World};
use crate::support::{Server, installed_browser};

/// A link to a file, here or in a new window, and the file.
async fn site() -> anyhow::Result<String> {
    const PAGE: &str = "<!doctype html><title>links</title>\
        <a style='position:fixed;left:0;top:0;width:200px;height:100px;display:block' \
          href='/file'>get</a>";
    const WINDOW: &str = "<!doctype html><title>window</title>\
        <a style='position:fixed;left:0;top:0;width:200px;height:100px;display:block' \
          target=_blank href='/file'>get</a>";
    let file = || async {
        let kept = (CONTENT_DISPOSITION, "attachment; filename=report.PDF");
        ([kept], "kept")
    };
    let router = Router::new()
        .route("/", get(|| async { Html(PAGE) }))
        .route("/file", get(file))
        .route("/window", get(|| async { Html(WINDOW) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = format!("http://{}/", listener.local_addr()?);
    tokio::spawn(async move { axum::serve(listener, router).await });
    Ok(address)
}

async fn fetch(server: &Server, query: &str) -> anyhow::Result<(u16, String, String)> {
    let address = format!(
        "http://{}/api/preview-stream/download?{query}",
        server.address
    );
    let client = Client::builder(TokioExecutor::new()).build_http::<Empty<Bytes>>();
    let response = client.get(address.parse()?).await?;
    let status = response.status().as_u16();
    let headers = [CONTENT_TYPE, CONTENT_DISPOSITION]
        .map(|name| {
            let value = response.headers().get(name);
            value.and_then(|value| value.to_str().ok()).unwrap_or("")
        })
        .join(" | ");
    let body = response.into_body().collect().await?.to_bytes();
    Ok((status, headers, String::from_utf8(body.to_vec())?))
}

/// Where the one file a tab holds is.
fn file_of(server: &Server) -> std::path::PathBuf {
    let root = server.home.path().join("userdata/server-browser/downloads");
    std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|directory| !directory.ends_with("incoming"))
        .filter_map(|directory| std::fs::read_dir(directory).ok()?.next()?.ok())
        .map(|entry| entry.path())
        .next()
        .unwrap_or_default()
}

/// The files under the downloads directory, with their modes.
fn on_disk(server: &Server) -> Vec<(String, u32)> {
    let root = server.home.path().join("userdata/server-browser/downloads");
    let entries = |path: &std::path::Path| {
        std::fs::read_dir(path)
            .into_iter()
            .flatten()
            .filter_map(|entry| Some(entry.ok()?.path()))
            .collect::<Vec<_>>()
    };
    entries(&root)
        .iter()
        .flat_map(|directory| entries(directory))
        .map(|file| {
            let mode = file
                .metadata()
                .map_or(0, |found| found.permissions().mode());
            let extension = file.extension().unwrap_or_default();
            (extension.to_string_lossy().into_owned(), mode & 0o777)
        })
        .collect()
}

#[tokio::test]
async fn a_tab_opened_on_a_file_offers_it_until_the_tab_closes() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    let address = format!("{site}file");
    let tab = server.open_tab(&address).await?;
    let failed = server
        .until(|tab| tab["navStatus"]["download"].is_object())
        .await?;
    let status = &failed["navStatus"];
    assert_eq!(
        (
            &status["_tag"],
            &status["code"],
            &status["description"],
            &status["url"],
            &status["download"]["fileName"]
        ),
        (
            &json!("LoadFailed"),
            &json!(-3),
            &json!("ERR_ABORTED"),
            &json!(address),
            &json!("report.PDF")
        )
    );
    assert_eq!(on_disk(&server), [("pdf".to_owned(), 0o600)]);

    let id = status["download"]["id"].as_str().unwrap_or_default();
    let query = |tab: &str, id: &str, ticket: &str| {
        format!("threadId=t1&tabId={tab}&id={id}&wsTicket={ticket}")
    };
    let (code, headers, body) = fetch(&server, &query(&tab, id, "reader")).await?;
    assert_eq!((code, body.as_str()), (200, "kept"));
    assert_eq!(
        headers,
        "application/octet-stream | attachment; filename=\"report.PDF\""
    );
    // The agent is told where the file is, and may have changed it.
    let held = file_of(&server);
    std::fs::write(&held, "kept, and more")?;
    let (code, _, body) = fetch(&server, &query(&tab, id, "reader")).await?;
    assert_eq!((code, body.as_str()), (200, "kept, and more"));
    let other = server.home.path().join("other");
    std::fs::write(&other, "not the tab's")?;
    std::fs::remove_file(&held)?;
    std::os::unix::fs::symlink(&other, &held)?;
    assert_eq!(fetch(&server, &query(&tab, id, "reader")).await?.0, 404);
    assert_eq!(fetch(&server, &query(&tab, id, "nobody")).await?.0, 401);
    assert_eq!(fetch(&server, &query(&tab, id, "stranger")).await?.0, 403);
    for (tab, id) in [(tab.as_str(), "other"), ("other", id), (tab.as_str(), "")] {
        assert_eq!(fetch(&server, &query(tab, id, "reader")).await?.0, 404);
    }

    server
        .call("preview.close", json!({ "threadId": "t1", "tabId": tab }))
        .await
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    tokio::time::timeout(crate::support::PATIENCE, async {
        while !on_disk(&server).is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await?;
    assert_eq!(fetch(&server, &query(&tab, id, "reader")).await?.0, 404);
    server.stop().await
}

#[tokio::test]
async fn a_file_a_page_links_to_is_offered_to_whoever_holds_the_tab() -> anyhow::Result<()> {
    offered_by_a_link("", "links", 1).await
}

/// The window never becomes a tab, and the file is its opener's.
#[tokio::test]
async fn a_file_a_link_opens_in_a_new_window_is_offered_by_its_opener() -> anyhow::Result<()> {
    offered_by_a_link("window", "window", 2).await
}

async fn offered_by_a_link(path: &str, title: &str, tabs_after: usize) -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    let tab = server.open_tab(&format!("{site}{path}")).await?;
    server
        .until(|tab| tab["navStatus"]["title"] == title)
        .await?;
    let mut viewer = server.watch(&tab, "operator").await?;
    viewer
        .until_said(|said| said["type"] == "control" && said["controller"] == "you")
        .await?;
    for action in ["down", "up"] {
        viewer
            .send(json!({
                "type": "mouse", "action": action, "x": 100, "y": 50,
                "button": "left", "buttons": u32::from(action == "down"),
                "clickCount": 1, "modifiers": 0,
            }))
            .await?;
    }
    let offered: Value = viewer.until_said(|said| said["type"] == "download").await?;
    assert_eq!(
        offered,
        json!({
            "type": "download",
            "id": offered["id"],
            "fileName": "report.PDF",
            "sizeBytes": 4,
        })
    );
    // The page stays as it was. A window opened for the file is one more
    // tab, an empty one, as upstream's.
    let tabs = tokio::time::timeout(crate::support::PATIENCE, async {
        loop {
            let listed = server
                .call("preview.list", json!({ "threadId": "t1" }))
                .await
                .map_err(|error| anyhow::anyhow!("{error:?}"))?;
            let tabs = listed["sessions"].as_array().cloned().unwrap_or_default();
            // The click's navigation shows as loading until it is given up.
            if tabs.len() >= tabs_after && tabs[0]["navStatus"]["title"] == title {
                return anyhow::Ok(tabs);
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await??;
    assert_eq!(tabs.len(), tabs_after);
    for more in &tabs[1..] {
        assert_eq!(more["navStatus"]["_tag"], "Idle", "{more}");
    }
    let id = offered["id"].as_str().unwrap_or_default();
    let query = format!("threadId=t1&tabId={tab}&id={id}&wsTicket=reader");
    assert_eq!(fetch(&server, &query).await?.2, "kept");
    server.stop().await
}

/// The downloads of the agent's tab, once there is one.
async fn downloads_of(agents: &Agents) -> anyhow::Result<Value> {
    tokio::time::timeout(crate::support::PATIENCE, async {
        loop {
            let status = agents.status().await;
            let status = status.map_err(|error| anyhow::anyhow!("{error:?}"))?;
            if status["downloads"][0].is_object() {
                return anyhow::Ok(status["downloads"].clone());
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await?
}

#[tokio::test]
async fn an_agent_is_told_of_a_download_and_reads_where_it_is() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let site = site().await?;
    let world = World::start(&browser).await?;
    let agents = &world.agents;
    let address = format!("{site}file");
    // A new tab on a file: the call fails, and the tab stays with it.
    let opened = agents
        .call("one", Operation::Open, json!({ "url": address }), None)
        .await;
    let said = format!("{opened:?}");
    assert!(said.contains("it was downloaded instead."), "{said}");
    let first = downloads_of(agents).await?;
    let path = first[0]["path"].as_str().unwrap_or_default();
    assert_eq!(std::fs::read_to_string(path)?, "kept");
    agents
        .call("one", Operation::Navigate, json!({ "url": site }), None)
        .await
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let failed = agents
        .call("one", Operation::Navigate, json!({ "url": address }), None)
        .await;
    let said = format!("{failed:?}");
    assert!(
        said.contains(&format!(
            "{address} is a file this browser cannot show, so it was downloaded instead."
        )),
        "{said}"
    );
    let listed = tokio::time::timeout(crate::support::PATIENCE, async {
        loop {
            let listed = downloads_of(agents).await?;
            if listed.as_array().is_some_and(|listed| listed.len() == 2) {
                return anyhow::Ok(listed);
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await??;
    let path = listed[0]["path"].as_str().unwrap_or_default();
    assert_eq!(std::fs::read_to_string(path)?, "kept");
    assert_eq!(
        (
            &listed[0]["fileName"],
            &listed[0]["sizeBytes"],
            &listed[0]["url"]
        ),
        (&json!("report.PDF"), &json!(4), &json!(address))
    );
    world.server.shutdown().await;
    Ok(())
}
