//! `preview_act` and `preview_wait_for` on a real page.

use axum::Router;
use axum::response::Html;
use axum::routing::get;
use serde_json::{Value, json};
use talia_preview::tools::broker::{Failure, Operation};

use crate::agent::World;
use crate::support::installed_browser;

const PAGE: &str = r#"<!doctype html><title>act</title>
<style>#box { height: 100px; overflow: auto } #tall { height: 3000px }</style>
<form onsubmit="event.preventDefault(); log('submitted')">
  <label>Name <input id="name"></label>
  <label>Notes <textarea id="notes"></textarea></label>
  <label>Day <input id="day" type="date"></label>
  <label>Pick <select id="pick"><option value="a">Apple</option><option value="b">Banana</option></select></label>
</form>
<button id="go" onclick="log('clicked ' + event.detail)">Go</button>
<button id="gone" onclick="this.remove()">Remove me</button>
<button id="ask" onclick="alert('sure?'); log('answered')">Ask</button>
<p id="over" onmouseover="log('hovered')">Over here</p>
<input id="file" type="file" onchange="log('file ' + this.files[0].name + ' ' + this.files[0].size)">
<p id="from" draggable="true" ondragstart="event.dataTransfer.setData('text/plain', 'cargo')">From</p>
<p id="to" ondragover="event.preventDefault()"
   ondrop="event.preventDefault(); log('dropped ' + event.dataTransfer.getData('text/plain'))">To</p>
<div id="box"><div id="tall"></div></div>
<iframe srcdoc="<input id=inner autofocus>"></iframe>
<div id="tall2" style="height: 3000px"></div>
<script>
  const said = [];
  const log = (text) => said.push(text);
  addEventListener('keydown', (event) => {
    if (event.ctrlKey || event.key === 'Escape') log('key ' + (event.ctrlKey ? 'ctrl+' : '') + event.key);
  });
</script>"#;

/// The ref of the line of the tree that has `wanted`, as a locator.
fn locator(tree: &str, wanted: &str) -> String {
    let line = tree.lines().find(|line| line.contains(wanted));
    let name = line
        .and_then(|line| line.split("[ref=").nth(1))
        .and_then(|rest| rest.split(']').next());
    match name {
        Some(name) => format!("aria-ref={name}"),
        None => panic!("no ref for {wanted} in\n{tree}"),
    }
}

fn told(failure: Failure) -> anyhow::Error {
    anyhow::anyhow!("{}: {}", failure.tag, failure.message)
}

#[tokio::test]
async fn an_agent_acts_on_a_page_and_waits_for_it() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("no headless shell of Playwright's: skipped");
        return Ok(());
    };
    let world = World::start(&browser).await?;
    let agents = &world.agents;
    let app = Router::new().route("/", get(|| async { Html(PAGE) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = format!("http://{}/", listener.local_addr()?);
    tokio::spawn(async move { axum::serve(listener, app).await });
    let open = json!({ "url": address, "show": false });
    agents
        .call("one", Operation::Open, open, None)
        .await
        .map_err(told)?;

    let act = |operation, input: Value| agents.call("one", operation, input, None);
    let value =
        |expression: &'static str| async move { agents.value(expression).await.map_err(told) };
    let said = || value("said.splice(0).join(', ')");

    let page = act(Operation::Snapshot, json!({})).await.map_err(told)?;
    let tree = page["accessibilityTree"].as_str().unwrap_or_default();
    let name = locator(tree, "textbox \"Name\"");

    // Typing into a ref, over what is there, and into what has the focus.
    let typing = json!({ "locator": name, "text": "Ann é 😀" });
    act(Operation::Type, typing).await.map_err(told)?;
    assert_eq!(
        value("document.querySelector('#name').value").await?,
        "Ann é 😀"
    );
    let typing = json!({ "selector": "#name", "text": "Bo", "clear": true });
    act(Operation::Type, typing).await.map_err(told)?;
    act(Operation::Type, json!({ "text": "by" }))
        .await
        .map_err(told)?;
    assert_eq!(
        value("document.querySelector('#name').value").await?,
        "Boby"
    );
    act(Operation::Type, json!({ "text": "Al", "clear": true }))
        .await
        .map_err(told)?;
    assert_eq!(value("document.querySelector('#name').value").await?, "Al");
    let typing = json!({ "locator": "#notes", "text": "one\ntwo" });
    act(Operation::Type, typing).await.map_err(told)?;
    assert_eq!(
        value("document.querySelector('#notes').value").await?,
        "one\ntwo"
    );
    let typing = json!({ "locator": "#day", "text": "2026-01-31", "clear": true });
    act(Operation::Type, typing).await.map_err(told)?;
    assert_eq!(
        value("document.querySelector('#day').value").await?,
        "2026-01-31"
    );
    let refused = act(Operation::Type, json!({ "locator": "#go", "text": "x" })).await;
    assert_eq!(
        refused.map_err(|failure| failure.tag),
        Err("PreviewAutomationTargetNotEditableError".to_owned())
    );

    // Emptying the focused field pressed keys the page saw, as upstream's does.
    assert_eq!(said().await?, "key ctrl+Control, key ctrl+A");

    // Keys.
    act(Operation::Click, json!({ "locator": "#name" }))
        .await
        .map_err(told)?;
    act(Operation::Press, json!({ "key": "Enter" }))
        .await
        .map_err(told)?;
    act(
        Operation::Press,
        json!({ "key": "k", "modifiers": ["Control"] }),
    )
    .await
    .map_err(told)?;
    act(Operation::Press, json!({ "key": "Escape" }))
        .await
        .map_err(told)?;
    assert_eq!(
        said().await?,
        "submitted, key ctrl+Control, key ctrl+k, key Escape"
    );

    // Choosing.
    let picking = json!({ "locator": "#pick", "values": ["Banana"] });
    let picked = act(Operation::Select, picking).await.map_err(told)?;
    assert_eq!(picked, json!({ "selected": ["b"] }));
    let picking = json!({ "locator": "#name", "values": ["b"] });
    let refused = act(Operation::Select, picking).await;
    // The broker says it in words of its own.
    assert_eq!(
        refused.map_err(|failure| failure.tag),
        Err("PreviewAutomationTargetNotEditableError".to_owned())
    );

    // Pointing.
    let twice = json!({ "locator": "role=button[name='Go']", "clickCount": 2 });
    act(Operation::Click, twice).await.map_err(told)?;
    assert_eq!(said().await?, "clicked 1, clicked 2");
    act(Operation::Hover, json!({ "locator": "#over" }))
        .await
        .map_err(told)?;
    assert_eq!(said().await?, "hovered");
    act(
        Operation::Drag,
        json!({ "source": "#from", "target": "#to" }),
    )
    .await
    .map_err(told)?;
    assert_eq!(said().await?, "dropped cargo");

    // A file.
    let file = world.home.path().join("note.txt");
    std::fs::write(&file, "12345")?;
    let upload = json!({ "locator": "#file", "paths": [file] });
    act(Operation::Upload, upload).await.map_err(told)?;
    assert_eq!(said().await?, "file note.txt 5");
    let upload = json!({ "locator": "#file", "paths": ["note.txt"] });
    let refused = act(Operation::Upload, upload).await;
    let message = refused
        .err()
        .map(|failure| failure.message)
        .unwrap_or_default();
    assert!(
        message.ends_with("Upload paths must be absolute: note.txt"),
        "{message}"
    );

    // Scrolling, the page and one part of it.
    act(
        Operation::Scroll,
        json!({ "locator": "#box", "deltaY": 40 }),
    )
    .await
    .map_err(told)?;
    assert_eq!(value("document.querySelector('#box').scrollTop").await?, 40);
    act(Operation::Scroll, json!({ "deltaY": 100 }))
        .await
        .map_err(told)?;
    assert_eq!(value("scrollY > 0").await?, true);

    // A frame takes what is typed when it has the focus.
    value("document.querySelector('iframe').contentDocument.querySelector('input').focus()")
        .await?;
    act(Operation::Type, json!({ "text": "inside" }))
        .await
        .map_err(told)?;
    assert_eq!(
        value("document.querySelector('iframe').contentDocument.querySelector('input').value")
            .await?,
        "inside"
    );

    // Waiting.
    value("setTimeout(() => document.body.append('arrived'), 300)").await?;
    let waiting = json!({ "text": "arrived", "locator": "#go", "urlIncludes": "127.0.0.1" });
    act(Operation::WaitFor, waiting).await.map_err(told)?;
    let waiting = json!({ "selector": "#never", "timeoutMs": 200 });
    let refused = act(Operation::WaitFor, waiting).await;
    let message = refused
        .err()
        .map(|failure| failure.message)
        .unwrap_or_default();
    assert!(message.contains("200ms"), "{message}");
    let refused = act(Operation::WaitFor, json!({ "locator": "css=[" })).await;
    assert_eq!(
        refused.map_err(|failure| failure.tag),
        Err("PreviewAutomationInvalidSelectorError".to_owned())
    );
    let refused = act(Operation::Click, json!({ "locator": "aria-ref=e999" })).await;
    assert_eq!(
        refused.map_err(|failure| failure.tag),
        Err("PreviewAutomationInvalidSelectorError".to_owned())
    );

    // What removes its target is clicked once; a dialog does not hold the call.
    act(Operation::Click, json!({ "locator": "#gone" }))
        .await
        .map_err(told)?;
    let refused = act(
        Operation::Click,
        json!({ "locator": "#gone", "timeoutMs": 300 }),
    )
    .await;
    let message = refused
        .err()
        .map(|failure| failure.message)
        .unwrap_or_default();
    assert!(
        message.contains("No element matches \"#gone\""),
        "{message}"
    );
    act(Operation::Click, json!({ "locator": "#ask" }))
        .await
        .map_err(told)?;
    let status = agents.status().await.map_err(told)?;
    assert_eq!(status["dialog"]["message"], "sure?");
    let refused = act(Operation::Click, json!({ "locator": "#go" })).await;
    assert_eq!(
        refused.map_err(|failure| failure.tag),
        Err("PreviewAutomationControlInterruptedError".to_owned())
    );
    act(Operation::Dialog, json!({ "accept": true }))
        .await
        .map_err(told)?;
    assert_eq!(said().await?, "answered");

    let page = act(Operation::Snapshot, json!({})).await.map_err(told)?;
    let timeline = page["actionTimeline"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(timeline.len() > 20, "{timeline:?}");
    assert!(
        timeline
            .iter()
            .any(|entry| entry["status"] == "failed" && entry["error"].is_string()),
        "{timeline:?}"
    );
    world.server.shutdown().await;
    Ok(())
}
