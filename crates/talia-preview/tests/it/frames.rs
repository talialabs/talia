//! A frame that runs in a process of its own. The pinned headless shell keeps
//! the frames of other sites in the page's process; it keeps one apart when the
//! frame's answer asks for it (`Origin-Agent-Cluster`).

use axum::Router;
use axum::http::header;
use axum::response::Html;
use axum::routing::get;
use serde_json::json;
use talia_preview::tools::broker::Operation;

use crate::agent::World;
use crate::support::installed_browser;

/// Serves the `pages` by path, `{port}` in them replaced by the port, and
/// gives the address of the first as `a.localhost`. Those whose path begins
/// with `/apart` ask to be kept apart, which holds for their whole origin: put
/// them on another host name (`http://b.localhost:{port}/apart`).
pub async fn serve(pages: &[(&'static str, &'static str)]) -> anyhow::Result<String> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let mut router = Router::new();
    for &(path, page) in pages {
        let page = page.replace("{port}", &port.to_string());
        let apart = path.starts_with("/apart");
        router = router.route(
            path,
            get(move || async move {
                let asked = if apart { "?1" } else { "?0" };
                (
                    [(
                        header::HeaderName::from_static("origin-agent-cluster"),
                        asked,
                    )],
                    Html(page),
                )
            }),
        );
    }
    tokio::spawn(async move { axum::serve(listener, router).await });
    Ok(format!("http://a.localhost:{port}{}", pages[0].0))
}

/// Waits until the browser keeps `count` frames of its tabs apart.
pub async fn until_apart(world: &World, count: usize) -> anyhow::Result<()> {
    for _ in 0..100 {
        if world.server.frames_apart().await == count {
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    anyhow::bail!("{} frames are apart", world.server.frames_apart().await)
}

#[tokio::test]
async fn a_frame_apart_has_a_session_while_it_is_there() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("no headless shell of Playwright's: skipped");
        return Ok(());
    };
    let world = World::start(&browser).await?;
    let address = serve(&[
        (
            "/",
            "<iframe src='http://b.localhost:{port}/apart'></iframe>",
        ),
        (
            "/apart",
            "<iframe src='http://a.localhost:{port}/back'></iframe>",
        ),
        ("/back", "<p>back</p>"),
        ("/near", "<p>near</p>"),
    ])
    .await?;
    let open = json!({ "url": address, "show": false });
    let opened = world.agents.call("one", Operation::Open, open, None).await;
    assert!(opened.is_ok(), "{opened:?}");
    // The frame, and the frame of the page's own site inside it.
    until_apart(&world, 2).await?;
    let go = |to: &str| format!("document.querySelector('iframe').src = '{to}'");
    let near = format!("{address}near");
    for (to, apart) in [
        (near.clone(), 0),
        (format!("{}apart", address.replace("//a.", "//b.")), 2),
        (near, 0),
    ] {
        world
            .agents
            .value(&go(&to))
            .await
            .map_err(|failure| anyhow::anyhow!(failure.message))?;
        until_apart(&world, apart).await?;
    }
    world.server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_snapshot_reads_a_frame_apart_without_its_passwords() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("no headless shell of Playwright's: skipped");
        return Ok(());
    };
    let world = World::start(&browser).await?;
    let address = serve(&[
        (
            "/",
            "<p>Top says hunter2 and swordfish</p>\
             <iframe title=pay src='http://b.localhost:{port}/apart'></iframe>",
        ),
        // In it a frame of the page's own site, which has its own process
        // too: the frame between is of another.
        (
            "/apart",
            "<label>Card <input type=password value=hunter2></label><button>Buy</button>\
             <input value='kept hunter2'><p>you typed hunter2</p>\
             <iframe src='http://a.localhost:{port}/back'></iframe>",
        ),
        (
            "/back",
            "<input type=password value=swordfish><p>swordfish again</p><a href='#'>inner link</a>",
        ),
    ])
    .await?;
    let open = json!({ "url": address, "show": false });
    let opened = world.agents.call("one", Operation::Open, open, None).await;
    assert!(opened.is_ok(), "{opened:?}");
    until_apart(&world, 2).await?;

    let page = snapshot(&world, "inner link").await?;
    let tree = page["accessibilityTree"].as_str().unwrap_or_default();
    assert!(tree.contains("button \"Buy\" [ref=t3-"), "{tree}");
    assert!(tree.contains("-f1e"), "{tree}");
    assert!(tree.contains("-f2e"), "{tree}");
    let told = page.to_string().replace("data:image", "");
    assert!(!told.contains("hunter2"), "{told}");
    assert!(!told.contains("swordfish"), "{told}");
    let visible = page["visibleText"].as_str().unwrap_or_default();
    assert!(
        visible.contains("Top says •••••••• and ••••••••"),
        "{visible}"
    );
    world.server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_frame_apart_whose_passwords_cannot_be_read_fails_the_snapshot() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("no headless shell of Playwright's: skipped");
        return Ok(());
    };
    let world = World::start(&browser).await?;
    // A lone half of a pair is in the hidden field's value, so that the answer
    // to the reading of hidden values is not understood: none comes. The tree
    // does not show a field nobody sees, and is answered.
    let address = serve(&[
        (
            "/",
            "<iframe src='http://b.localhost:{port}/apart'></iframe>",
        ),
        (
            "/apart",
            "<input type=password id=odd style='display:none'><p>hunter2 shown</p>\
             <script>odd.value = 'hunter2\\ud800'</script>",
        ),
    ])
    .await?;
    let open = json!({ "url": address, "show": false });
    let opened = world.agents.call("one", Operation::Open, open, None).await;
    assert!(opened.is_ok(), "{opened:?}");
    until_apart(&world, 1).await?;
    let failed = world
        .agents
        .call("one", Operation::Snapshot, json!({}), None)
        .await;
    let failed = failed.map(|page| page.to_string().replace("hunter2", "SHOWN"));
    let Err(failure) = failed else {
        anyhow::bail!("the snapshot was taken: {failed:?}");
    };
    assert_eq!(failure.tag, "PreviewAutomationTimeoutError");
    assert!(!failure.message.contains("hunter2"), "{}", failure.message);
    world.server.shutdown().await;
    Ok(())
}

/// A snapshot whose tree has `wanted`, once the frames have loaded.
async fn snapshot(world: &World, wanted: &str) -> anyhow::Result<serde_json::Value> {
    let mut last = serde_json::Value::Null;
    for _ in 0..40 {
        let taken = world
            .agents
            .call("one", Operation::Snapshot, json!({}), None)
            .await;
        if let Ok(page) = taken {
            let tree = page["accessibilityTree"].as_str().unwrap_or_default();
            if tree.contains(wanted) {
                return Ok(page);
            }
            last = page["accessibilityTree"].clone();
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    anyhow::bail!("no {wanted} in {last}")
}
