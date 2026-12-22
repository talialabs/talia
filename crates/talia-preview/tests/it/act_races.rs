//! What can go wrong between an action and its page: a page that is busy, that
//! navigates, that covers or moves what is aimed at, or that opens a dialog.

use std::sync::Arc;

use axum::Router;
use axum::http::header;
use axum::response::Html;
use axum::routing::get;
use serde_json::{Value, json};
use talia_preview::tools::broker::{Failure, Operation};
use tokio::sync::Notify;

use crate::agent::World;
use crate::support::installed_browser;

fn told(failure: Failure) -> anyhow::Error {
    anyhow::anyhow!("{}: {}", failure.tag, failure.message)
}

/// A browser with one tab on `/` of the pages, or `None` without a browser.
async fn opened(pages: Router) -> anyhow::Result<Option<(World, String)>> {
    let Some(browser) = installed_browser() else {
        eprintln!("no headless shell of Playwright's: skipped");
        return Ok(None);
    };
    let world = World::start(&browser).await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = format!("http://{}", listener.local_addr()?);
    tokio::spawn(async move { axum::serve(listener, pages).await });
    let open = json!({ "url": format!("{address}/"), "show": false });
    world
        .agents
        .call("one", Operation::Open, open, None)
        .await
        .map_err(told)?;
    Ok(Some((world, address)))
}

fn page(html: &'static str) -> Router {
    Router::new().route("/", get(move || async move { Html(html) }))
}

impl World {
    async fn act(&self, operation: Operation, input: Value) -> Result<Value, Failure> {
        self.agents.call("one", operation, input, None).await
    }

    async fn read(&self, expression: &str) -> anyhow::Result<Value> {
        self.agents.value(expression).await.map_err(told)
    }
}

fn message(done: Result<Value, Failure>) -> String {
    match done {
        Ok(value) => panic!("it succeeded: {value}"),
        Err(failure) => failure.message,
    }
}

#[tokio::test]
async fn a_wait_on_a_busy_page_ends_and_frees_the_tab() -> anyhow::Result<()> {
    let pages = page("<title>busy</title><p>here</p>").route(
        "/next",
        get(|| async { Html("<title>next</title><p>there</p>") }),
    );
    let Some((world, address)) = opened(pages).await? else {
        return Ok(());
    };
    // The page stops answering a moment after this has been answered.
    world.read("setTimeout(() => { for (;;); }, 50); 1").await?;
    for waiting in [
        json!({ "text": "never", "timeoutMs": 400 }),
        json!({ "locator": "#never", "timeoutMs": 400 }),
    ] {
        let refused = world.act(Operation::WaitFor, waiting).await;
        assert_eq!(
            refused.map_err(|failure| failure.tag),
            Err("PreviewAutomationTimeoutError".to_owned())
        );
    }
    // The tab's turn is free again.
    let next = json!({ "url": format!("{address}/next") });
    world.act(Operation::Navigate, next).await.map_err(told)?;
    assert_eq!(world.read("document.title").await?, "next");
    world.server.shutdown().await;
    Ok(())
}

const COVERED: &str = r#"<title>covered</title>
<style>button, input, p { position: absolute; left: 0; top: 0 }</style>
<button id="go" style="width: 80px; height: 30px">Go</button>
<input type="password" value="hunter2" style="width: 300px; height: 100px">
<p id="below" style="top: 200px">below</p>"#;

#[tokio::test]
async fn what_covers_a_target_is_not_told() -> anyhow::Result<()> {
    let Some((world, _)) = opened(page(COVERED)).await? else {
        return Ok(());
    };
    let click = json!({ "locator": "#go", "timeoutMs": 400 });
    let said = message(world.act(Operation::Click, click).await);
    assert!(
        said.contains("Playwright last saw: element is visible, enabled and stable."),
        "{said}"
    );
    assert!(!said.contains("hunter2"), "{said}");
    let hover = json!({ "locator": "#go", "timeoutMs": 400 });
    let drag = json!({ "source": "#go", "target": "#below", "timeoutMs": 400 });
    for (operation, input) in [(Operation::Hover, hover), (Operation::Drag, drag)] {
        let said = message(world.act(operation, input).await);
        assert!(!said.contains("hunter2"), "{said}");
    }
    let page = world
        .act(Operation::Snapshot, json!({}))
        .await
        .map_err(told)?;
    let all = page.to_string();
    assert!(!all.contains("hunter2"), "{all}");
    world.server.shutdown().await;
    Ok(())
}

const FIELDS: &str = r#"<title>fields</title>
<input id="a" value="one"><input id="b" value="two">
<input id="day" type="date" disabled><input id="shut" value="kept" disabled>"#;

#[tokio::test]
async fn a_named_field_is_emptied_without_the_focus_and_only_when_it_takes_text()
-> anyhow::Result<()> {
    let Some((world, _)) = opened(page(FIELDS)).await? else {
        return Ok(());
    };
    world.read("document.querySelector('#a').focus()").await?;
    let typing = json!({ "locator": "#b", "text": "new", "clear": true });
    world.act(Operation::Type, typing).await.map_err(told)?;
    assert_eq!(
        world.read("document.querySelector('#b').value").await?,
        "new"
    );
    assert_eq!(
        world.read("document.querySelector('#a').value").await?,
        "one"
    );
    for (field, text, value) in [("#day", "2026-01-31", ""), ("#shut", "x", "kept")] {
        let typing = json!({ "locator": field, "text": text, "clear": true, "timeoutMs": 400 });
        let refused = world.act(Operation::Type, typing).await;
        assert_eq!(
            refused.map_err(|failure| failure.tag),
            Err("PreviewAutomationTimeoutError".to_owned()),
            "{field}"
        );
        let read = format!("document.querySelector('{field}').value");
        assert_eq!(world.read(&read).await?, value);
    }
    world.server.shutdown().await;
    Ok(())
}

const ASKING: &str = r#"<title>asking</title>
<input id="k" onkeydown="if (event.key === 'b') confirm('sure?')">
<select id="s" onchange="alert('chosen')"><option>a</option><option>b</option></select>"#;

/// Answers the dialog the page shows next.
async fn answer(world: &World) -> anyhow::Result<()> {
    for _ in 0..1_000 {
        let status = world.agents.status().await.map_err(told)?;
        if status["dialog"].is_object() {
            world
                .act(Operation::Dialog, json!({ "accept": true }))
                .await
                .map_err(told)?;
            return Ok(());
        }
        tokio::task::yield_now().await;
    }
    anyhow::bail!("no dialog came")
}

#[tokio::test]
async fn a_dialog_does_not_turn_another_action_into_a_success() -> anyhow::Result<()> {
    let Some((world, _)) = opened(page(ASKING)).await? else {
        return Ok(());
    };
    // Answered while it types, the rest is typed too.
    let typing = json!({ "locator": "#k", "text": "abc" });
    let (typed, answered) = tokio::join!(world.act(Operation::Type, typing), answer(&world));
    answered?;
    typed.map_err(told)?;
    assert_eq!(
        world.read("document.querySelector('#k').value").await?,
        "abc"
    );
    // Left open, the action says that it did not finish.
    let picking = json!({ "locator": "#s", "values": ["b"], "timeoutMs": 800 });
    let refused = world.act(Operation::Select, picking).await;
    assert_eq!(
        refused.map_err(|failure| failure.tag),
        Err("PreviewAutomationTimeoutError".to_owned())
    );
    answer(&world).await?;
    world.server.shutdown().await;
    Ok(())
}

/// A page that loads itself again and again before it has what is aimed at.
const RELOADING: &str = r#"<title>reloading</title><body><script>
  const times = Number(sessionStorage.times || 0);
  if (times < 12) {
    sessionStorage.times = times + 1;
    setTimeout(() => location.reload(), times % 4 * 5);
  } else {
    document.body.innerHTML = '<input id="late"><button onclick="document.title = 1">Late</button>';
  }
</script>"#;

#[tokio::test]
async fn an_action_looks_again_after_a_navigation() -> anyhow::Result<()> {
    let Some((world, _)) = opened(page(RELOADING)).await? else {
        return Ok(());
    };
    let click = json!({ "locator": "text=Late" });
    world.act(Operation::Click, click).await.map_err(told)?;
    assert_eq!(world.read("document.title").await?, "1");
    // The old document is emptied, so that only a new one has the field.
    world
        .read("document.body.innerHTML = ''; sessionStorage.times = 0; location.reload()")
        .await?;
    let typing = json!({ "locator": "#late", "text": "there", "clear": true });
    world.act(Operation::Type, typing).await.map_err(told)?;
    assert_eq!(
        world.read("document.querySelector('#late').value").await?,
        "there"
    );
    world.server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_click_waits_for_the_page_it_asks_for() -> anyhow::Result<()> {
    let (asked, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let pages = page("<title>first</title><a href=\"/slow\">go</a> <a href=\"/file\">file</a>")
        .route("/slow", {
            let (asked, release) = (Arc::clone(&asked), Arc::clone(&release));
            get(move || async move {
                asked.notify_one();
                release.notified().await;
                Html("<title>slow</title>")
            })
        })
        .route(
            "/file",
            get(|| async {
                let kept = [(header::CONTENT_DISPOSITION, "attachment; filename=a.txt")];
                (kept, "kept")
            }),
        );
    let Some((world, _)) = opened(pages).await? else {
        return Ok(());
    };
    // A link to a download asks for a page that never comes.
    let click = json!({ "locator": "text=file", "timeoutMs": 5_000 });
    world.act(Operation::Click, click).await.map_err(told)?;
    let click = world.act(Operation::Click, json!({ "locator": "text=go" }));
    tokio::pin!(click);
    let early = tokio::select! {
        biased;
        done = &mut click => Some(done),
        () = async {
            asked.notified().await;
            // Long enough for a click that does not wait to be over.
            for _ in 0..3 {
                let _ = world.agents.status().await;
            }
        } => None,
    };
    assert!(early.is_none(), "{early:?}");
    release.notify_one();
    click.await.map_err(told)?;
    // The new document is there, if not yet read.
    assert_eq!(world.read("location.pathname").await?, "/slow");
    world.server.shutdown().await;
    Ok(())
}

/// The first pointer over the page brings something over the button for a
/// while.
const SHY: &str = r#"<title>shy</title>
<button style="position: absolute; left: 0; top: 0; width: 80px; height: 30px"
        onclick="document.title = 'button'">Go</button>
<script>
  addEventListener('mousemove', () => {
    const over = document.createElement('div');
    over.style = 'position: fixed; inset: 0';
    over.onclick = () => { document.title = 'overlay'; };
    document.body.append(over);
    setTimeout(() => over.remove(), 200);
  }, { once: true });
</script>"#;

#[tokio::test]
async fn a_click_looks_again_once_the_pointer_is_over_the_target() -> anyhow::Result<()> {
    let Some((world, _)) = opened(page(SHY)).await? else {
        return Ok(());
    };
    world
        .act(Operation::Click, json!({ "locator": "text=Go" }))
        .await
        .map_err(told)?;
    assert_eq!(world.read("document.title").await?, "button");
    world.server.shutdown().await;
    Ok(())
}

const FILES: &str = r#"<title>files</title>
<input id="one" type="file"><input id="many" type="file" multiple>
<p id="from" draggable="true">From</p><p id="hidden" style="display: none">To</p>
<p id="over">Over</p>
<script>addEventListener('mousemove', (event) => { window.held = event.buttons; });</script>"#;

#[tokio::test]
async fn files_are_checked_and_a_drag_given_up_lets_go() -> anyhow::Result<()> {
    let Some((world, _)) = opened(page(FILES)).await? else {
        return Ok(());
    };
    let folder = world.home.path().join("upload");
    std::fs::create_dir(&folder)?;
    let (a, b) = (folder.join("a.txt"), folder.join("b.txt"));
    std::fs::write(&a, "a")?;
    std::fs::write(&b, "b")?;
    let count = "document.querySelector('#many').files.length";
    let both = json!({ "locator": "#many", "paths": [a, b] });
    world.act(Operation::Upload, both).await.map_err(told)?;
    assert_eq!(world.read(count).await?, 2);
    for (paths, wanted) in [
        (json!([folder.join("missing")]), "ENOENT"),
        (json!([a, b]), "Non-multiple file input"),
        (json!([folder]), "File input does not support directories"),
    ] {
        let upload = json!({ "locator": "#one", "paths": paths });
        let said = message(world.act(Operation::Upload, upload).await);
        assert!(said.contains(wanted), "{said}");
    }
    let chosen = "document.querySelector('#one').files.length";
    assert_eq!(world.read(chosen).await?, 0);

    let drag = json!({ "source": "#from", "target": "#hidden", "timeoutMs": 500 });
    message(world.act(Operation::Drag, drag).await);
    world
        .act(Operation::Hover, json!({ "locator": "#over" }))
        .await
        .map_err(told)?;
    assert_eq!(world.read("window.held").await?, 0);
    world.server.shutdown().await;
    Ok(())
}

const FRAMED: &str = r#"<title>framed</title>
<iframe id="inner" srcdoc="<input><button onclick='parent.document.title = 1'>In</button>"></iframe>"#;

#[tokio::test]
async fn a_locator_steps_into_a_frame() -> anyhow::Result<()> {
    let Some((world, _)) = opened(page(FRAMED)).await? else {
        return Ok(());
    };
    let inside = |rest: &str| format!("#inner >> internal:control=enter-frame >> {rest}");
    let waiting = json!({ "locator": inside("text=In") });
    world.act(Operation::WaitFor, waiting).await.map_err(told)?;
    let typing = json!({ "locator": inside("input"), "text": "hi" });
    world.act(Operation::Type, typing).await.map_err(told)?;
    let click = json!({ "locator": inside("text=In") });
    world.act(Operation::Click, click).await.map_err(told)?;
    let both = "document.title + document.querySelector('#inner').contentDocument.querySelector('input').value";
    assert_eq!(world.read(both).await?, "1hi");
    world.server.shutdown().await;
    Ok(())
}
