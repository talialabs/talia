//! The panel's socket: who may watch and drive a tab, what a viewer gets, and
//! what its input does on the page.

use std::sync::Arc;
use std::time::Duration;

use futures_util::future::BoxFuture;
use serde_json::{Value, json};
use talia_prims::{Clock, SystemClock};

use crate::support::{PATIENCE, Server, installed_browser, processes_under, site};

fn controller(said: &Value) -> Option<&str> {
    (said["type"] == "control")
        .then(|| said["controller"].as_str())
        .flatten()
}

fn title(tab: &Value) -> &str {
    tab["navStatus"]["title"].as_str().unwrap_or_default()
}

async fn click(viewer: &mut crate::support::Viewer, x: u32, y: u32) -> anyhow::Result<()> {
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

#[tokio::test]
async fn a_socket_needs_a_session_that_may_read() -> anyhow::Result<()> {
    let server = Server::start(None).await?;
    let tab = server.open_tab("localhost:1").await?;
    let refused = |ticket: &str| format!("threadId=t1&tabId={tab}&wsTicket={ticket}");
    assert_eq!(server.connect(&refused("nobody")).await.err(), Some(401));
    assert_eq!(server.connect(&refused("stranger")).await.err(), Some(403));
    assert_eq!(
        server.connect("threadId=t1&wsTicket=operator").await.err(),
        Some(404)
    );
    server.stop().await
}

#[tokio::test]
async fn a_tab_that_is_not_there_is_a_close_code() -> anyhow::Result<()> {
    let server = Server::start(None).await?;
    let mut viewer = server.watch("tab_9", "operator").await?;
    assert_eq!(viewer.until_closed().await?, (4404, "tab closed".into()));
    server.stop().await
}

#[tokio::test]
async fn without_a_browser_the_viewer_is_told_why() -> anyhow::Result<()> {
    let server = Server::start(None).await?;
    let tab = server.open_tab("localhost:1").await?;
    let mut viewer = server.watch(&tab, "operator").await?;
    let said = viewer
        .until_said(|said| said["type"] == "unavailable")
        .await?;
    let message = said["message"].as_str().unwrap_or_default();
    assert_eq!(
        message,
        "T3 could not install its headless browser: The download from storage.googleapis.com failed. Check this machine's network access. Try again."
    );
    assert_eq!(viewer.until_closed().await?.0, 4500);
    server.stop().await
}

/// Every size the page has had is in its title, and `read` once it has looked
/// for 2 s. The button lies below what a viewer's 640 by 400 would reach.
const SIZED: &str = "<!doctype html><title>sized</title><style>body{margin:0}</style>\
    <button style='position:fixed;left:0;top:680px;width:200px;height:40px' \
      onclick='low = true'>low</button>\
    <script>\
      let low = false, reads = 0;\
      const sizes = new Set();\
      setInterval(() => {\
        sizes.add(innerWidth + 'x' + innerHeight);\
        document.title = [...sizes].join() + (low ? ' low' : '') + (++reads < 20 ? '' : ' read');\
      }, 100);\
    </script>";

/// A picture smaller than the page is shrunk after it is taken: a clip scale
/// would leave the page laid out at the picture's size.
#[tokio::test]
async fn a_small_viewer_does_not_shrink_the_page() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let site = crate::frames::serve(&[("/", SIZED)]).await?;
    let server = Server::start(Some(&browser)).await?;
    let tab = server.open_tab(&site).await?;
    server
        .until(|tab| title(tab).starts_with("1280x800"))
        .await?;

    // Each viewer takes 640 by 400 at most, and both get a picture as they
    // join: with a clip scale, the two pictures at once left the page small.
    let mut viewer = server.watch(&tab, "operator").await?;
    viewer
        .until_said(|said| controller(said) == Some("you"))
        .await?;
    let _watcher = server.watch(&tab, "reader").await?;
    let reading = viewer.until_pictures(usize::MAX);
    if let Ok(read) = tokio::time::timeout(Duration::from_millis(2500), reading).await {
        read?;
    }
    assert_eq!(viewer.width, 640);
    let shown = server.until(|tab| title(tab).ends_with("read")).await?;
    assert_eq!(title(&shown), "1280x800 read");

    click(&mut viewer, 100, 700).await?;
    server
        .until(|tab| title(tab) == "1280x800 low read")
        .await?;
    server.stop().await
}

/// The machine's clock read at a quarter of its pace, so that motion, 4
/// pictures in 300 ms of it, comes about on a busy machine too: without it no
/// sharp picture is owed. The half second for shrinking a still, or what is
/// left of it, is over as soon as it starts, and the two seconds for the still
/// itself are as long as a test waits.
struct Hasty(SystemClock);

const SLOW: u32 = 4;

impl Clock for Hasty {
    fn now_millis(&self) -> i64 {
        self.0.now_millis()
    }

    fn monotonic(&self) -> Duration {
        self.0.monotonic() / SLOW
    }

    fn sleep(&self, duration: Duration) -> BoxFuture<'static, ()> {
        self.0.sleep(match duration.as_millis() {
            // Past what a page's motion is timed by, 200 ms.
            201..=500 => Duration::ZERO,
            2000 => PATIENCE,
            _ => duration * SLOW,
        })
    }
}

/// Moves for a while once somebody has had time to look, and then rests.
const MOVES: &str = "<!doctype html><p>words</p><script>\
    setTimeout(() => {\
      let turns = 0;\
      const turning = setInterval(() => {\
        document.body.style.background = turns % 2 ? 'red' : 'blue';\
        if (++turns === 40) clearInterval(turning);\
      }, 25);\
    }, 1000);</script>";

/// The sharp picture of a page that came to rest goes out whole when shrinking
/// it takes too long, as upstream's. The pictures the screencast sends as it
/// starts afresh are newer than the first try, which is taken again.
#[tokio::test]
async fn a_still_that_cannot_be_shrunk_in_time_is_sent_whole() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let site = crate::frames::serve(&[("/", MOVES)]).await?;
    let clock = Arc::new(Hasty(SystemClock::new()));
    let server = Server::start_on(clock, tempfile::tempdir()?, Some(&browser)).await?;
    let tab = server.open_tab(&site).await?;
    server
        .until(|tab| tab["navStatus"]["_tag"] == "Success")
        .await?;
    let mut viewer = server.watch(&tab, "reader").await?;
    // The page at twice its size, as it is captured.
    viewer.until_width(2560).await?;
    server.stop().await
}

#[tokio::test]
async fn a_viewer_sees_the_page_and_drives_it() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    let tab = server.open_tab(&site).await?;
    let loaded = server
        .until(|tab| tab["navStatus"]["_tag"] == "Success" && title(tab) == "first")
        .await?;
    assert_eq!(loaded["headless"], true);
    assert_eq!(loaded["canGoBack"], false);

    let mut viewer = server.watch(&tab, "operator").await?;
    viewer
        .until_said(|said| controller(said) == Some("you"))
        .await?;
    viewer.until_said(|said| said["type"] == "viewport").await?;
    viewer.until_pictures(1).await?;
    assert_eq!(viewer.said[0], json!({ "type": "frameCapSupported" }));

    click(&mut viewer, 100, 50).await?;
    server.until(|tab| title(tab) == "clicked").await?;
    viewer.until_pictures(2).await?;

    click(&mut viewer, 100, 140).await?;
    viewer
        .send(json!({ "type": "probe", "x": 100, "y": 140 }))
        .await?;
    let probed = viewer.until_said(|said| said["type"] == "probe").await?;
    assert_eq!(probed["editable"], true);
    for (key, code) in [("h", "KeyH"), ("i", "KeyI")] {
        for action in ["down", "up"] {
            let text = (action == "down").then_some(key);
            viewer
                .send(json!({
                    "type": "key", "action": action, "key": key, "code": code,
                    "text": text, "modifiers": 0,
                }))
                .await?;
        }
    }
    viewer
        .send(json!({ "type": "text", "text": " there" }))
        .await?;
    server.until(|tab| title(tab) == "typed hi there").await?;

    let second = format!("{site}second");
    viewer
        .send(json!({ "type": "navigate", "url": second }))
        .await?;
    let moved = server
        .until(|tab| title(tab) == "second" && tab["navStatus"]["_tag"] == "Success")
        .await?;
    assert_eq!(moved["canGoBack"], true);
    viewer
        .send(json!({ "type": "history", "delta": -1 }))
        .await?;
    server
        .until(|tab| title(tab) == "first" && tab["canGoForward"] == true)
        .await?;

    // Nothing but web addresses, whatever the viewer asks for.
    viewer
        .send(json!({ "type": "navigate", "url": "file:///etc/passwd" }))
        .await?;
    viewer
        .send(json!({ "type": "navigate", "url": second }))
        .await?;
    server.until(|tab| title(tab) == "second").await?;

    server
        .call("preview.close", json!({ "threadId": "t1", "tabId": tab }))
        .await
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    assert_eq!(viewer.until_closed().await?.0, 4404);
    let home = server.home.path().to_owned();
    server.stop().await?;
    assert_eq!(processes_under(&home), Vec::<u32>::new());
    Ok(())
}

#[tokio::test]
async fn a_viewer_that_may_only_read_changes_nothing() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    let tab = server.open_tab(&site).await?;
    server.until(|tab| title(tab) == "first").await?;

    let mut reader = server.watch(&tab, "reader").await?;
    let control = reader.until_said(|said| said["type"] == "control").await?;
    assert_eq!(control["canOperate"], false);
    assert_eq!(control["controller"], "unclaimed");
    reader.until_pictures(1).await?;
    reader.send(json!({ "type": "takeControl" })).await?;
    click(&mut reader, 100, 50).await?;
    reader
        .send(json!({ "type": "navigate", "url": format!("{site}second") }))
        .await?;

    // The one who may operate finds the page untouched and takes it.
    let mut operator = server.watch(&tab, "operator").await?;
    operator
        .until_said(|said| controller(said) == Some("you"))
        .await?;
    reader
        .until_said(|said| controller(said) == Some("another-viewer"))
        .await?;
    assert_eq!(title(&server.tab().await?), "first");

    // A session that is revoked loses its socket.
    let open = server
        .open
        .lock()
        .map(|open| open.clone())
        .unwrap_or_default();
    open.iter()
        .for_each(tokio_util::sync::CancellationToken::cancel);
    assert_eq!(operator.until_closed().await?.0, 1000);
    assert_eq!(reader.until_closed().await?.0, 1000);
    server.stop().await
}

#[tokio::test]
async fn a_select_offers_its_options_to_the_viewer() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    let tab = server.open_tab(&format!("{site}select")).await?;
    server.until(|tab| title(tab) == "select").await?;
    let mut viewer = server.watch(&tab, "operator").await?;
    viewer
        .until_said(|said| controller(said) == Some("you"))
        .await?;

    click(&mut viewer, 100, 20).await?;
    let menu = viewer
        .until_said(|said| said["type"] == "selectMenu")
        .await?;
    assert_eq!(
        menu,
        json!({
            "type": "selectMenu",
            "id": menu["id"],
            "options": [
                { "label": "One", "disabled": false },
                { "label": "Two", "disabled": false },
                { "label": "Three", "disabled": true },
            ],
            "selectedIndex": 0,
            "x": 0, "y": 0, "width": 200, "height": 40,
        })
    );
    // Only the offer made last is answered.
    for (id, index) in [(&json!("another"), 2), (&menu["id"], 1)] {
        viewer
            .send(json!({ "type": "selectMenu", "id": id, "index": index }))
            .await?;
    }
    server.until(|tab| title(tab) == "chose two").await?;

    // What moves the select, or takes its document away, takes the menu back.
    let wheel =
        json!({ "type": "wheel", "x": 100, "y": 300, "deltaX": 0, "deltaY": 50, "modifiers": 0 });
    let navigate = json!({ "type": "navigate", "url": format!("{site}second") });
    let mut offered = vec![menu["id"].clone()];
    for moves in [wheel, navigate] {
        click(&mut viewer, 100, 20).await?;
        let menu = viewer
            .until_said(|said| said["type"] == "selectMenu" && !offered.contains(&said["id"]))
            .await?;
        assert_eq!(menu["selectedIndex"], 1);
        viewer.send(moves).await?;
        viewer
            .until_said(|said| said["type"] == "selectMenuClosed" && said["id"] == menu["id"])
            .await?;
        offered.push(menu["id"].clone());
    }
    server.stop().await
}

#[tokio::test]
async fn a_press_that_picks_a_select_opens_no_list() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    let tab = server.open_tab(&format!("{site}select")).await?;
    server.until(|tab| title(tab) == "select").await?;
    let mut viewer = server.watch(&tab, "operator").await?;
    viewer
        .until_said(|said| controller(said) == Some("you"))
        .await?;

    viewer.send(json!({ "type": "pick", "on": true })).await?;
    viewer.until_said(|said| said["type"] == "picking").await?;
    click(&mut viewer, 100, 20).await?;
    // A list would have been offered before what was selected is told.
    let said = viewer
        .until_said(|said| said["type"] == "selection" || said["type"] == "selectMenu")
        .await?;
    assert_eq!(said["type"], "selection");
    viewer
        .send(json!({ "type": "pick", "op": "submit" }))
        .await?;
    let said = viewer.until_said(|said| said["type"] == "picked").await?;
    assert_eq!(said["elements"][0]["element"]["tagName"], "select");
    server.stop().await
}

#[tokio::test]
async fn elements_are_selected_restyled_and_put_back() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    let tab = server.open_tab(&format!("{site}pick")).await?;
    server.until(|tab| title(tab) == "pick").await?;
    let mut viewer = server.watch(&tab, "operator").await?;
    viewer
        .until_said(|said| controller(said) == Some("you"))
        .await?;
    // `until_said` looks at all that was said so far, so each wait names what is new.
    let selection = |count: usize, changes: u64| {
        move |said: &Value| {
            said["type"] == "selection"
                && said["elements"].as_array().map(Vec::len) == Some(count)
                && said["changes"] == changes
        }
    };

    viewer.send(json!({ "type": "pick", "on": true })).await?;
    viewer.until_said(|said| said["many"] == true).await?;
    click(&mut viewer, 100, 20).await?;
    viewer.until_said(selection(1, 0)).await?;
    // Shift adds, as upstream's picker has it.
    for action in ["down", "up"] {
        viewer
            .send(json!({
                "type": "mouse", "action": action, "x": 100, "y": 140,
                "button": "left", "buttons": u32::from(action == "down"),
                "clickCount": 1, "modifiers": 8,
            }))
            .await?;
    }
    viewer.until_said(selection(2, 0)).await?;

    viewer
        .send(
            json!({ "type": "pick", "op": "style", "property": "color", "value": "rgb(1, 2, 3)" }),
        )
        .await?;
    let said = viewer.until_said(selection(2, 2)).await?;
    assert_eq!(said["styles"]["color"], "rgb(1, 2, 3)");

    viewer
        .send(json!({ "type": "pick", "op": "submit" }))
        .await?;
    let said = viewer.until_said(|said| said["type"] == "picked").await?;
    assert_eq!(said["elements"][1]["element"]["tagName"], "button");
    assert_eq!(said["styleChanges"][0]["property"], "color");
    assert_eq!(said["styleChanges"][0]["value"], "rgb(1, 2, 3)");
    assert!(said["styleChanges"][0]["selector"].is_string());

    // A second press takes one away, and its looks come back.
    click(&mut viewer, 100, 20).await?;
    viewer.until_said(selection(1, 1)).await?;

    // A dragged box selects what stands in it.
    viewer
        .send(json!({
            "type": "pick", "op": "rect", "x": 0, "y": 0, "width": 300, "height": 110,
        }))
        .await?;
    let said = viewer.until_said(|said| said["type"] == "boxed").await?;
    assert_eq!(said["found"], 1);
    viewer
        .send(json!({ "type": "pick", "op": "erase", "x": 100, "y": 20 }))
        .await?;
    let said = viewer.until_said(|said| said["type"] == "erased").await?;
    assert_eq!(said["element"], true);

    // Ending puts the page back: the second button's colour was never its own.
    viewer.send(json!({ "type": "pick", "on": false })).await?;
    viewer.send(json!({ "type": "pick", "on": true })).await?;
    viewer.until_said(|said| said["many"] == true).await?;
    click(&mut viewer, 100, 140).await?;
    viewer
        .until_said(|said| said["styles"]["color"] == "rgb(0, 0, 255)")
        .await?;
    server.stop().await
}

/// A form answers to the names of its controls: its looks are set and put back all the same.
#[tokio::test]
async fn a_form_with_a_control_called_style_is_put_back() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    let tab = server.open_tab(&format!("{site}form")).await?;
    server.until(|tab| title(tab) == "form").await?;
    let mut viewer = server.watch(&tab, "operator").await?;
    viewer
        .until_said(|said| controller(said) == Some("you"))
        .await?;

    viewer.send(json!({ "type": "pick", "on": true })).await?;
    viewer.until_said(|said| said["many"] == true).await?;
    click(&mut viewer, 100, 20).await?;
    viewer
        .until_said(|said| said["styles"]["color"] == "rgb(255, 0, 0)")
        .await?;
    for action in ["down", "up"] {
        viewer
            .send(json!({
                "type": "mouse", "action": action, "x": 100, "y": 140,
                "button": "left", "buttons": u32::from(action == "down"),
                "clickCount": 1, "modifiers": 8,
            }))
            .await?;
    }
    viewer
        .send(
            json!({ "type": "pick", "op": "style", "property": "color", "value": "rgb(1, 2, 3)" }),
        )
        .await?;
    viewer
        .until_said(|said| said["changes"] == 2 && said["styles"]["color"] == "rgb(1, 2, 3)")
        .await?;

    // Ending puts both back, and picking begins again on the same page.
    viewer.send(json!({ "type": "pick", "on": false })).await?;
    for (y, colour) in [(20, "rgb(255, 0, 0)"), (140, "rgb(0, 0, 255)")] {
        viewer.said.clear();
        viewer.send(json!({ "type": "pick", "on": true })).await?;
        viewer.until_said(|said| said["many"] == true).await?;
        click(&mut viewer, 100, y).await?;
        viewer
            .until_said(|said| said["styles"]["color"] == colour)
            .await?;
        viewer.send(json!({ "type": "pick", "on": false })).await?;
    }
    server.stop().await
}

#[tokio::test]
async fn a_picked_element_of_react_says_its_component() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    let tab = server.open_tab(&format!("{site}react")).await?;
    server.until(|tab| title(tab) == "react").await?;
    let mut viewer = server.watch(&tab, "operator").await?;
    viewer
        .until_said(|said| controller(said) == Some("you"))
        .await?;

    viewer.send(json!({ "type": "pick", "on": true })).await?;
    viewer.until_said(|said| said["type"] == "picking").await?;
    let element = picked(&mut viewer, 100, 20).await?;
    assert_eq!(element["tagName"], "button");
    assert_eq!(element["componentName"], "GoButton");
    let source = &element["source"];
    assert_eq!(source["fileName"], format!("{site}react"));
    assert_eq!(source["lineNumber"], 6);
    server.stop().await
}

/// A tab on a page of the test site, watched by the one who holds it.
async fn held(page: &str) -> anyhow::Result<Option<(Server, crate::support::Viewer)>> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(None);
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    let tab = server.open_tab(&format!("{site}{page}")).await?;
    server.until(|tab| title(tab) == page).await?;
    let mut viewer = server.watch(&tab, "operator").await?;
    viewer
        .until_said(|said| controller(said) == Some("you"))
        .await?;
    Ok(Some((server, viewer)))
}

async fn pick_on(viewer: &mut crate::support::Viewer) -> anyhow::Result<()> {
    viewer.said.clear();
    viewer.send(json!({ "type": "pick", "on": true })).await?;
    viewer.until_said(|said| said["type"] == "picking").await?;
    Ok(())
}

/// Selects what is at a point and hands it in; null where the server says nothing can be.
async fn picked(viewer: &mut crate::support::Viewer, x: u32, y: u32) -> anyhow::Result<Value> {
    viewer.said.clear();
    click(viewer, x, y).await?;
    let said = viewer
        .until_said(|said| said["type"] == "selection" || said["type"] == "picked")
        .await?;
    if said["type"] == "selection" {
        viewer
            .send(json!({ "type": "pick", "op": "submit" }))
            .await?;
    }
    let said = viewer.until_said(|said| said["type"] == "picked").await?;
    Ok(said["elements"][0]["element"].clone())
}

#[tokio::test]
async fn the_page_and_its_frames_hear_nothing_of_a_press_that_picks() -> anyhow::Result<()> {
    let Some((server, mut viewer)) = held("deaf").await? else {
        return Ok(());
    };
    pick_on(&mut viewer).await?;
    assert_eq!(picked(&mut viewer, 100, 50).await?["tagName"], "button");
    pick_on(&mut viewer).await?;
    assert_eq!(picked(&mut viewer, 100, 170).await?["tagName"], "iframe");
    // A press that picks nothing is heard, and is the only one that was.
    viewer.send(json!({ "type": "pick", "on": false })).await?;
    click(&mut viewer, 150, 50).await?;
    server
        .until(|tab| title(tab).starts_with("heard 150"))
        .await?;
    let title = title(&server.tab().await?).to_owned();
    assert!(!title.contains("100"), "{title}");
    server.stop().await
}

/// A press as a viewer sends it while it is picking.
async fn marked_click(viewer: &mut crate::support::Viewer, x: u32, y: u32) -> anyhow::Result<()> {
    for action in ["down", "up"] {
        viewer
            .send(json!({
                "type": "mouse", "action": action, "x": x, "y": y,
                "button": "left", "buttons": u32::from(action == "down"),
                "clickCount": 1, "modifiers": 0, "picking": true,
            }))
            .await?;
    }
    Ok(())
}

/// The page saw the press at 150 and no other.
async fn heard_only_at_150(server: &Server) -> anyhow::Result<()> {
    server
        .until(|tab| title(tab).starts_with("heard 150"))
        .await?;
    let title = title(&server.tab().await?).to_owned();
    assert!(!title.contains("100"), "{title}");
    Ok(())
}

#[tokio::test]
async fn a_press_sent_while_picking_is_dropped_once_picking_is_over() -> anyhow::Result<()> {
    let Some((server, mut viewer)) = held("deaf").await? else {
        return Ok(());
    };
    // A viewer that never began, as one that came back after a lost connection.
    marked_click(&mut viewer, 100, 50).await?;
    // One whose "off" passed a press still waiting.
    pick_on(&mut viewer).await?;
    viewer.send(json!({ "type": "pick", "on": false })).await?;
    marked_click(&mut viewer, 100, 50).await?;
    click(&mut viewer, 150, 50).await?;
    heard_only_at_150(&server).await?;
    server.stop().await
}

#[tokio::test]
async fn an_off_that_passes_its_on_leaves_picking_off() -> anyhow::Result<()> {
    let Some((server, mut viewer)) = held("deaf").await? else {
        return Ok(());
    };
    viewer.said.clear();
    viewer.send(json!({ "type": "pick", "on": true })).await?;
    viewer.send(json!({ "type": "pick", "on": false })).await?;
    // Queued behind the start: it reaches the page, which would be picked from were it on.
    click(&mut viewer, 150, 50).await?;
    heard_only_at_150(&server).await?;
    assert!(!viewer.said.iter().any(|said| said["type"] == "picking"));
    server.stop().await
}

#[tokio::test]
async fn a_page_showing_a_dialog_can_be_let_go_and_picking_goes_with_it() -> anyhow::Result<()> {
    let Some((server, mut viewer)) = held("later").await? else {
        return Ok(());
    };
    click(&mut viewer, 100, 50).await?;
    pick_on(&mut viewer).await?;
    viewer
        .until_said(|said| said["type"] == "control" && !said["dialog"].is_null())
        .await?;
    viewer.said.clear();
    viewer.send(json!({ "type": "releaseControl" })).await?;
    viewer
        .until_said(|said| controller(said).is_some_and(|one| one != "you"))
        .await?;
    viewer.said.clear();
    viewer.send(json!({ "type": "takeControl" })).await?;
    viewer
        .until_said(|said| controller(said) == Some("you"))
        .await?;
    viewer
        .send(json!({ "type": "dialog", "accept": true }))
        .await?;
    // The next press reaches the page, which raises its dialog again.
    viewer.said.clear();
    click(&mut viewer, 100, 50).await?;
    let said = viewer
        .until_said(|said| {
            said["type"] == "picked" || said["type"] == "control" && !said["dialog"].is_null()
        })
        .await?;
    assert_eq!(said["type"], "control");
    server.stop().await
}

#[tokio::test]
async fn a_page_that_went_on_picks_nothing() -> anyhow::Result<()> {
    let Some((server, mut viewer)) = held("later").await? else {
        return Ok(());
    };
    click(&mut viewer, 100, 140).await?;
    pick_on(&mut viewer).await?;
    server.until(|tab| title(tab) == "second").await?;
    assert_eq!(picked(&mut viewer, 100, 50).await?, Value::Null);
    server.stop().await
}

#[tokio::test]
async fn half_a_character_in_a_page_still_lets_it_be_picked() -> anyhow::Result<()> {
    let Some((server, mut viewer)) = held("lone").await? else {
        return Ok(());
    };
    pick_on(&mut viewer).await?;
    let element = picked(&mut viewer, 100, 50).await?;
    let html = element["htmlPreview"].as_str().unwrap_or_default();
    assert!(html.contains("a\u{fffd}b"), "{element}");
    server.stop().await
}

#[tokio::test]
async fn what_a_copy_key_copies_goes_to_the_viewer() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    let tab = server.open_tab(&format!("{site}copy")).await?;
    server
        .until(|tab| title(tab) == "copy" && tab["navStatus"]["_tag"] == "Success")
        .await?;
    let mut viewer = server.watch(&tab, "operator").await?;
    viewer
        .until_said(|said| controller(said) == Some("you"))
        .await?;

    for (key, code, modifiers) in [("c", "KeyC", 2), ("r", "KeyR", 0), ("c", "KeyC", 4)] {
        for action in ["down", "up"] {
            viewer
                .send(json!({
                    "type": "key", "action": action, "key": key, "code": code,
                    "modifiers": modifiers,
                }))
                .await?;
        }
    }
    for copied in ["copy me", "replaced"] {
        viewer
            .until_said(|said| said["type"] == "clipboard" && said["text"] == copied)
            .await?;
    }
    server.stop().await
}

#[tokio::test]
async fn pictures_are_small_while_the_page_moves() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    let tab = server.open_tab(&format!("{site}moving")).await?;
    server.until(|tab| title(tab) == "moving").await?;
    let mut viewer = server.watch(&tab, "operator").await?;
    viewer
        .until_said(|said| controller(said) == Some("you"))
        .await?;
    // The viewer asks for at most 640 across.
    viewer.until_width(320).await?;
    click(&mut viewer, 100, 140).await?;
    viewer.until_width(640).await?;
    server.stop().await
}

#[tokio::test]
async fn a_service_worker_may_set_a_badge() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    server.open_tab(&format!("{site}badge")).await?;
    server.until(|tab| title(tab) == "badged").await?;
    server.stop().await
}

/// A pinch comes as the wheel with Control. A board zooms itself by it, and a page that does nothing
/// with it stays where it is.
#[tokio::test]
async fn the_wheel_with_control_is_the_pages_and_scrolls_nothing() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    let tab = server.open_tab(&format!("{site}board")).await?;
    server.until(|tab| title(tab) == "board").await?;
    let mut viewer = server.watch(&tab, "operator").await?;
    viewer
        .until_said(|said| controller(said) == Some("you"))
        .await?;
    let wheel = |by: i32, modifiers: u32| json!({ "type": "wheel", "x": 100, "y": 80, "deltaX": 0, "deltaY": by, "modifiers": modifiers });
    for (by, modifiers, seen) in [
        (-5, 2, "zoom true -5 100 80"),
        (-7, 4, "zoom false -7 100 80"),
        (9, 0, "pan false 9 100 80"),
    ] {
        viewer.send(wheel(by, modifiers)).await?;
        server.until(|tab| title(tab) == seen).await?;
    }

    viewer
        .send(json!({ "type": "navigate", "url": format!("{site}tall") }))
        .await?;
    server.until(|tab| title(tab) == "tall").await?;
    // The page's own listeners find it as nobody's.
    for (by, seen) in [(60, "wheel 1 false"), (61, "wheel 2 false")] {
        viewer.send(wheel(by, 2)).await?;
        server.until(|tab| title(tab) == seen).await?;
    }
    // As far as the wheel alone went, and no further.
    viewer.send(wheel(62, 0)).await?;
    server.until(|tab| title(tab) == "scrolled 62").await?;
    server.stop().await
}
