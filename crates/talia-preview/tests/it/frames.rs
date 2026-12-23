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
                ([(header::HeaderName::from_static("origin-agent-cluster"), asked)], Html(page))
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
        ("/", "<iframe src='http://b.localhost:{port}/apart'></iframe>"),
        ("/apart", "<iframe src='http://a.localhost:{port}/back'></iframe>"),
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
