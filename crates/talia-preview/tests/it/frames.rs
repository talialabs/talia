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
    let mut last = String::new();
    for _ in 0..40 {
        let taken = world
            .agents
            .call("one", Operation::Snapshot, json!({}), None)
            .await;
        match taken {
            Ok(page) => {
                let tree = page["accessibilityTree"].as_str().unwrap_or_default();
                if tree.contains(wanted) {
                    return Ok(page);
                }
                last = format!("no {wanted} in {tree}");
            }
            Err(failure) => last = format!("{}: {}", failure.tag, failure.message),
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    anyhow::bail!("{last}")
}

const HOLDER: &str = "<!doctype html><title>holder</title><p>top</p>\
    <iframe title=apart style='margin:40px 0 0 60px;border:7px solid;padding:9px;width:600px;height:400px' \
      src='http://b.localhost:{port}/apart'></iframe>\
    <iframe title=near style='margin-left:30px;border:6px solid;height:60px' \
      src='http://c.localhost:{port}/near'></iframe>\
    <script>const said = []; onmessage = (event) => said.push(event.data);\
      const cover = () => { const over = document.createElement('div');\
        over.style = 'position:fixed;inset:0'; document.body.append(over); };</script>";
const INSIDE: &str = "<!doctype html>\
    <script>const log = (text) => top.postMessage(text, '*');\
      onkeydown = (event) => { if (event.key === 'Enter') log('key Enter'); };</script>\
    <label>Name <input id=name oninput=\"log('name ' + this.value)\"></label>\
    <button onclick=\"log('clicked')\">Go</button>\
    <button onclick=\"alert('the frame says'); log('answered')\">Ask</button>\
    <select onchange=\"log('chose ' + this.value)\">\
      <option value=a>Apple</option><option value=b>Banana</option></select>\
    <div id=box style='height:40px;overflow:auto' onscroll=\"log('scrolled')\">\
      <div style='height:500px'>tall</div></div>\
    <iframe title=within style='width:200px;height:50px;border:3px solid' \
      srcdoc=\"<button onclick=&quot;top.postMessage('within', '*')&quot;>Within</button>\">\
    </iframe>\
    <iframe title=deep style='width:300px;height:90px;border:5px solid' \
      src='http://a.localhost:{port}/back'></iframe>\
    <div style='height:900px'></div><button onclick=\"log('bottom')\">Bottom</button>";
const NEAR: &str = "<button onclick=\"top.postMessage('near', '*')\">Near</button>";
const DEEPEST: &str = "<button onclick=\"top.postMessage('deep', '*')\">Deep</button>\
    <input oninput=\"top.postMessage('deep typed ' + this.value, '*')\">";

#[tokio::test]
async fn an_agent_acts_in_a_frame_apart_and_in_one_inside_it() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("no headless shell of Playwright's: skipped");
        return Ok(());
    };
    let world = World::start(&browser).await?;
    let address = serve(&[
        ("/", HOLDER),
        ("/apart", INSIDE),
        ("/back", DEEPEST),
        ("/near", NEAR),
    ])
    .await?;
    let open = json!({ "url": address, "show": false });
    let opened = world.agents.call("one", Operation::Open, open, None).await;
    assert!(opened.is_ok(), "{opened:?}");
    until_apart(&world, 2).await?;
    let page = snapshot(&world, "button \"Deep\"").await?;
    let tree = page["accessibilityTree"].as_str().unwrap_or_default();
    let act = |operation, input: serde_json::Value| {
        let agents = &world.agents;
        async move {
            let done = agents.call("one", operation, input, None).await;
            done.map_err(|failure| anyhow::anyhow!("{}: {}", failure.tag, failure.message))
        }
    };
    let said = || async {
        // The frames' messages take a turn to arrive.
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let said = world.agents.value("said.splice(0).join(', ')").await;
        said.map_err(|failure| anyhow::anyhow!(failure.message))
    };

    // Frames apart, and the ones in their parent's process, by their refs.
    for (button, told) in [
        ("button \"Go\"", "clicked"),
        ("button \"Deep\"", "deep"),
        ("button \"Near\"", "near"),
        ("button \"Within\"", "within"),
    ] {
        act(
            Operation::Click,
            json!({ "locator": locator(tree, button) }),
        )
        .await?;
        assert_eq!(said().await?, told, "{button}");
    }

    // Typing into a ref, the key after it, and into what has the focus.
    let name = locator(tree, "textbox \"Name\"");
    act(Operation::Type, json!({ "locator": name, "text": "an" })).await?;
    act(Operation::Press, json!({ "key": "Enter" })).await?;
    act(Operation::Type, json!({ "text": "n" })).await?;
    assert_eq!(said().await?, "name a, name an, key Enter, name ann");
    act(
        Operation::Type,
        json!({ "locator": name, "text": "Bo", "clear": true }),
    )
    .await?;
    assert_eq!(said().await?, "name , name B, name Bo");
    // Two frames down, by a selector, then without one.
    let two = "iframe[title=apart] >> internal:control=enter-frame >> iframe[title=deep] >> internal:control=enter-frame >> ";
    let deep = format!("{two}input");
    act(Operation::Type, json!({ "locator": deep, "text": "x" })).await?;
    act(Operation::Type, json!({ "text": "y" })).await?;
    assert_eq!(said().await?, "deep typed x, deep typed xy");

    let pick = locator(tree, "combobox");
    let picked = act(
        Operation::Select,
        json!({ "locator": pick, "values": ["Banana"] }),
    )
    .await?;
    assert_eq!(picked, json!({ "selected": ["b"] }));
    assert_eq!(said().await?, "chose b");

    let one = "iframe[title=apart] >> internal:control=enter-frame >> ";
    let scrolled = format!("{one}#box");
    act(
        Operation::Scroll,
        json!({ "locator": scrolled, "deltaY": 30 }),
    )
    .await?;
    assert_eq!(said().await?, "scrolled");
    let tall = format!("{one}text=tall");
    act(Operation::WaitFor, json!({ "locator": tall })).await?;

    // Out of sight in the frame: it is scrolled to.
    let bottom = format!("{one}role=button[name='Bottom']");
    act(Operation::Click, json!({ "locator": bottom })).await?;
    assert_eq!(said().await?, "bottom");

    let ask = format!("{one}role=button[name='Ask']");
    act(Operation::Click, json!({ "locator": ask })).await?;
    act(Operation::Dialog, json!({ "accept": true })).await?;
    assert_eq!(said().await?, "answered");

    // What lies over the frame covers what is in it.
    let go = format!("{one}role=button[name='Go']");
    act(Operation::Click, json!({ "locator": go.clone() })).await?;
    assert_eq!(said().await?, "clicked");
    let covering = world.agents.value("cover()").await;
    assert!(covering.is_ok(), "{covering:?}");
    let covered = act(Operation::Click, json!({ "locator": go, "timeoutMs": 700 })).await;
    let message = covered
        .err()
        .map(|error| error.to_string())
        .unwrap_or_default();
    assert!(
        message.contains("PreviewAutomationTimeoutError"),
        "{message}"
    );
    assert_eq!(said().await?, "");
    world.server.shutdown().await;
    Ok(())
}

/// The browser tells places in a frame apart as if it were not scaled, so a
/// click there would land elsewhere: it is not made.
#[tokio::test]
async fn nothing_is_clicked_in_a_frame_apart_that_is_scaled_or_turned() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("no headless shell of Playwright's: skipped");
        return Ok(());
    };
    let world = World::start(&browser).await?;
    let address = serve(&[
        (
            "/",
            "<iframe style='width:600px;height:400px' src='http://b.localhost:{port}/apart'>\
             </iframe><script>const said = []; onmessage = (event) => said.push(event.data);\
             </script>",
        ),
        (
            "/apart",
            "<style>button { position: fixed; width: 100px; height: 40px }</style>\
             <button style='left:200px;top:200px' onclick=\"top.postMessage('pay', '*')\">Pay</button>\
             <button style='left:100px;top:100px' onclick=\"top.postMessage('other', '*')\">\
             Other</button>",
        ),
    ])
    .await?;
    let open = json!({ "url": address, "show": false });
    let opened = world.agents.call("one", Operation::Open, open, None).await;
    assert!(opened.is_ok(), "{opened:?}");
    until_apart(&world, 1).await?;
    snapshot(&world, "button \"Pay\"").await?;
    let pay = "iframe >> internal:control=enter-frame >> role=button[name='Pay']";
    for style in [
        "transform: scale(.5)",
        "scale: .5",
        "rotate: 30deg",
        "zoom: 2",
    ] {
        let set = format!(
            "document.querySelector('iframe').style.cssText = 'width:600px;height:400px;{style}'"
        );
        let set = world.agents.value(&set).await;
        assert!(set.is_ok(), "{set:?}");
        let input = json!({ "locator": pay, "timeoutMs": 2000 });
        let clicked = world
            .agents
            .call("one", Operation::Click, input, None)
            .await;
        let message = clicked.err().map(|failure| failure.message);
        assert!(
            message
                .as_deref()
                .is_some_and(|message| message.contains("Nothing was clicked")),
            "{style}: {message:?}"
        );
    }
    // Moved, not scaled, its places are right again.
    let set = "document.querySelector('iframe').style.cssText = \
               'width:600px;height:400px;transform: translate(40px, 30px)'";
    let set = world.agents.value(set).await;
    assert!(set.is_ok(), "{set:?}");
    let input = json!({ "locator": pay });
    let clicked = world
        .agents
        .call("one", Operation::Click, input, None)
        .await;
    assert!(clicked.is_ok(), "{clicked:?}");
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let said = world.agents.value("said.join()").await;
    assert_eq!(said.ok(), Some(json!("pay")));
    world.server.shutdown().await;
    Ok(())
}

/// A password filled in while the picture is taken and cleared before the
/// frames are read again: only the reading that comes with the tree sees it.
/// The page fills it as its visible text is read, which is after the first
/// reading of hidden values, and a second frame is busy, so that the last
/// reading comes a second after the tree. How long the picture takes differs
/// from machine to machine, so each try clears the field after another time.
#[tokio::test]
async fn a_password_filled_while_the_picture_is_taken_is_not_shown() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("no headless shell of Playwright's: skipped");
        return Ok(());
    };
    let world = World::start(&browser).await?;
    let address = serve(&[
        (
            "/",
            "<iframe src='http://b.localhost:{port}/apart'></iframe>\
             <iframe src='http://c.localhost:{port}/apart-busy'></iframe>\
             <script>var after = 0, reads = 0, idle = 0;\
             addEventListener('message', (event) => { if (event.data === 'idle') idle++; });\
             Object.defineProperty(document.body, 'innerText', { get() {\
               reads++; frames[0].postMessage(after, '*'); frames[1].postMessage(after, '*');\
               return 'read'; } });</script>",
        ),
        (
            "/apart",
            "<label>Word <input type=password id=word></label>\
             <script>onmessage = (event) => { word.value = 'hunter2';\
               setTimeout(() => { word.value = ''; }, event.data); };</script>",
        ),
        (
            "/apart-busy",
            "<p>slow</p><script>onmessage = (event) => {\
               const until = Date.now() + event.data + 2000; while (Date.now() < until);\
               parent.postMessage('idle', '*'); };</script>",
        ),
    ])
    .await?;
    let open = json!({ "url": address, "show": false });
    let opened = world.agents.call("one", Operation::Open, open, None).await;
    assert!(opened.is_ok(), "{opened:?}");
    until_apart(&world, 2).await?;
    let value = |expression: String| {
        let agents = &world.agents;
        async move {
            let value = agents.value(&expression).await;
            value.map_err(|failure| anyhow::anyhow!(failure.message))
        }
    };
    // A try shows something when the field was filled as the tree was read and
    // empty again by the last reading: one capture, and dots. The times are
    // closer together than the second between the two.
    let mut masked = false;
    let mut last = String::new();
    for after in (200..=4_200).step_by(400) {
        value(format!("after = {after}, reads = 0, idle = 0")).await?;
        let taken = world
            .agents
            .call("one", Operation::Snapshot, json!({}), None)
            .await;
        let once = value("reads".to_owned()).await? == json!(1);
        match taken {
            Ok(page) => {
                let tree = page["accessibilityTree"].to_string();
                last = tree.clone() + &page["visibleText"].to_string();
                assert!(!last.contains("hunter2"), "{after}: {last}");
                masked = once && tree.contains("••••••••");
            }
            Err(failure) => last = failure.message,
        }
        if masked {
            break;
        }
        // When the busy frame has answered, the field is empty again too.
        for _ in 0..100 {
            if value("idle >= reads".to_owned()).await? == json!(true) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }
    assert!(
        masked,
        "no tree was read while the field was filled: {last}"
    );
    world.server.shutdown().await;
    Ok(())
}

/// Two buttons that change places as a press arrives, as often as the page
/// was told to: what a page that watches the pointer can do between the last
/// look at it and the press.
const SWAPPING: &str = "<!doctype html>\
    <style>button { position: fixed; left: 100px; width: 100px; height: 40px }</style>\
    <button id=pay style='top:100px' onclick=\"top.postMessage('pay', '*')\">Pay</button>\
    <button id=allow style='top:200px' onclick=\"top.postMessage('allow', '*')\">Allow</button>\
    <script>var times = 0;\
      addEventListener('message', (event) => { if (event.data.times) times = event.data.times; });\
      addEventListener('pointerdown', () => { if (times-- > 0)\
        [pay.style.top, allow.style.top] = [allow.style.top, pay.style.top]; }, true);</script>";

/// Playwright's interceptor: a press that would arrive on something else is
/// held back, and the click is tried again, in a frame apart and in the page.
#[tokio::test]
async fn a_press_that_would_miss_its_target_reaches_nothing() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("no headless shell of Playwright's: skipped");
        return Ok(());
    };
    let world = World::start(&browser).await?;
    let address = serve(&[
        (
            "/",
            "<iframe style='width:600px;height:400px' src='http://b.localhost:{port}/apart'>\
             </iframe><script>const said = []; addEventListener('message', (event) => {\
             if (typeof event.data === 'string') said.push(event.data); });</script>",
        ),
        ("/apart", SWAPPING),
        ("/page", SWAPPING),
    ])
    .await?;
    let open = json!({ "url": address, "show": false });
    let opened = world.agents.call("one", Operation::Open, open, None).await;
    assert!(opened.is_ok(), "{opened:?}");
    until_apart(&world, 1).await?;
    snapshot(&world, "button \"Pay\"").await?;
    let value = |expression: String| {
        let agents = &world.agents;
        async move {
            let value = agents.value(&expression).await;
            value.map_err(|failure| anyhow::anyhow!(failure.message))
        }
    };
    let click = |locator: String, limit: u32| {
        let input = json!({ "locator": locator, "timeoutMs": limit });
        world.agents.call("one", Operation::Click, input, None)
    };
    let said = || async {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        value("said.splice(0).join()".to_owned()).await
    };
    let apart = "iframe >> internal:control=enter-frame >> ";
    for (within, to) in [(apart, "frames[0]"), ("", "window")] {
        if within.is_empty() {
            // The page itself, which hears its own buttons.
            let go = format!("location.href = '{address}page'");
            value(go).await?;
            let wait = json!({ "locator": "#pay" });
            let there = world.agents.call("one", Operation::WaitFor, wait, None);
            assert!(there.await.is_ok());
            value(
                "window.said = []; addEventListener('message', (event) => {\
                 if (typeof event.data === 'string') said.push(event.data); })"
                    .to_owned(),
            )
            .await?;
        }
        let pay = format!("{within}role=button[name='Pay']");
        // Once: the second try finds the button where it is now.
        value(format!("{to}.postMessage({{ times: 1 }}, '*')")).await?;
        let clicked = click(pay.clone(), 5_000).await;
        assert!(clicked.is_ok(), "{within}: {clicked:?}");
        assert_eq!(said().await?, "pay", "{within}");
        // Every time: nothing is pressed, and the agent is told.
        value(format!("{to}.postMessage({{ times: 1000 }}, '*')")).await?;
        let clicked = click(pay, 900).await;
        let failure = clicked.err().map(|failure| failure.tag);
        assert_eq!(
            failure.as_deref(),
            Some("PreviewAutomationTimeoutError"),
            "{within}"
        );
        assert_eq!(said().await?, "", "{within}");
    }
    world.server.shutdown().await;
    Ok(())
}

/// A page that puts something in the way of Pay as a press on it arrives, when
/// it is told to, and can then be busy for longer than an action waits.
const IN_THE_WAY: &str = "<!doctype html>\
    <style>button, div { position: fixed; left: 100px; top: 100px; width: 100px; height: 40px }\
    </style><button id=pay>Pay</button>\
    <button id=other style='top:200px' onclick=\"said.push('other')\">Other</button>\
    <button id=ask style='top:300px' onmousedown=\"alert('now')\" \
      onclick=\"said.push('asked')\">Ask</button>\
    <div id=cover style='display:none' onclick=\"said.push('cover')\"></div>\
    <script>var said = [], covering = false, busy = 0;\
      cover.textContent = 'half \\ud800 a character';\
      addEventListener('pointerdown', () => { if (!covering) return;\
        cover.style.display = 'block'; said.push('pressed');\
        const until = Date.now() + busy; busy = 0; while (Date.now() < until); }, true);\
      addEventListener('mousedown', () => { said.push('down'); const until = Date.now() + busy;\
        busy = 0; while (Date.now() < until); }, true);\
      addEventListener('mouseup', () => said.push('up'), true);\
      document.addEventListener('click', () => said.push('click'), true);</script>";

/// An action that ends with its press on the way: nothing gets through to what
/// is in the way, the button of a drag is let go, and the page takes the next
/// click. A dialog that opens on the press holds up neither.
#[tokio::test]
async fn a_press_given_up_leaves_nothing_behind() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("no headless shell of Playwright's: skipped");
        return Ok(());
    };
    let world = World::start(&browser).await?;
    let address = serve(&[("/", IN_THE_WAY)]).await?;
    let open = json!({ "url": address, "show": false });
    let opened = world.agents.call("one", Operation::Open, open, None).await;
    assert!(opened.is_ok(), "{opened:?}");
    let run = |expression: &'static str| {
        let agents = &world.agents;
        async move {
            let value = agents.value(expression).await;
            value.map_err(|failure| anyhow::anyhow!(failure.message))
        }
    };
    let act = |operation: Operation, input: serde_json::Value| {
        let agents = &world.agents;
        async move {
            let done = agents.call("one", operation, input, None).await;
            done.map_err(|failure| failure.tag)
        }
    };
    let timed_out = Err("PreviewAutomationTimeoutError".to_owned());
    let said = || async {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        run("said.splice(0).join()").await
    };
    // What a release brings arrives in its own time: it is waited for.
    let said_up_to = |last: &'static str| {
        let agents = &world.agents;
        async move {
            // After 10 s with what there is, for the failure to show.
            let wait = format!(
                "new Promise((done) => {{ const look = (left) => \
                 said.includes('{last}') || !left ? done(said.splice(0).join()) \
                 : setTimeout(look, 20, left - 1); look(500); }})"
            );
            let value = agents.value(&wait).await;
            value.map_err(|failure| anyhow::anyhow!(failure.message))
        }
    };

    // Given up while the page is busy with the press, which is before the
    // release: none of it arrives, of a double click neither.
    run("covering = true, busy = 4500").await?;
    let input = json!({ "locator": "#pay", "clickCount": 2, "timeoutMs": 3000 });
    assert_eq!(act(Operation::Click, input).await.map(drop), timed_out);
    assert_eq!(said().await?, "pressed,pressed");
    run("covering = false, cover.style.display = 'none'").await?;
    let input = json!({ "locator": "#other" });
    assert!(act(Operation::Click, input).await.is_ok());
    assert_eq!(said_up_to("other").await?, "down,up,click,other");

    // A drag given up with its press on the way lets go of the button: outside
    // the page, so the click the browser makes of that is not the button's.
    run("busy = 5500").await?;
    let input = json!({ "source": "#other", "target": "#pay", "timeoutMs": 3000 });
    assert_eq!(act(Operation::Drag, input).await.map(drop), timed_out);
    assert_eq!(said_up_to("click").await?, "down,up,click");

    // The dialog of the press holds up the click no more than the next one.
    // Whether the page still gets the release is the browser's to say: on a
    // busy machine it drops one that comes while the dialog is open.
    let input = json!({ "locator": "#ask" });
    assert!(act(Operation::Click, input).await.is_ok());
    let accept = json!({ "accept": true });
    assert!(act(Operation::Dialog, accept).await.is_ok());
    let input = json!({ "locator": "#other" });
    assert!(act(Operation::Click, input).await.is_ok());
    let heard = said_up_to("other").await?;
    let heard = heard.as_str().unwrap_or_default();
    assert!(heard.ends_with("down,up,click,other"), "{heard}");
    world.server.shutdown().await;
    Ok(())
}

/// What is in the way can hold half a character, which talia cannot read back;
/// the click that was held back is still no success.
#[tokio::test]
async fn a_click_held_back_by_what_cannot_be_read_is_not_a_success() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("no headless shell of Playwright's: skipped");
        return Ok(());
    };
    let world = World::start(&browser).await?;
    let address = serve(&[("/", IN_THE_WAY)]).await?;
    let open = json!({ "url": address, "show": false });
    let opened = world.agents.call("one", Operation::Open, open, None).await;
    assert!(opened.is_ok(), "{opened:?}");
    let covering = world.agents.value("covering = true").await;
    assert!(covering.is_ok());
    let input = json!({ "locator": "#pay", "timeoutMs": 3000 });
    let clicked = world
        .agents
        .call("one", Operation::Click, input, None)
        .await;
    assert_eq!(
        clicked.map(drop).map_err(|failure| failure.tag),
        Err("PreviewAutomationTimeoutError".to_owned())
    );
    let said = world.agents.value("said.join()").await;
    assert_eq!(said.ok(), Some(json!("pressed")));
    world.server.shutdown().await;
    Ok(())
}

/// A drag of the page's own, one a script follows with the mouse, and files.
const DRAGGED: &str = "<!doctype html>\
    <style>div, input { position: fixed; width: 80px; height: 40px }</style>\
    <script>const log = (text) => top.postMessage(text, '*');</script>\
    <div id=from draggable=true style='left:20px;top:20px' \
      ondragstart=\"event.dataTransfer.setData('text/plain', 'cargo')\">From</div>\
    <div id=to style='left:200px;top:20px' ondragover='event.preventDefault()' \
      ondrop=\"log('dropped ' + event.dataTransfer.getData('text/plain'))\">To</div>\
    <div id=handle style='left:20px;top:120px' \
      onmousedown=\"window.onmouseup = (up) => { log('let go on ' + up.target.id); window.onmouseup = null; }\">\
      Handle</div>\
    <div id=slot style='left:200px;top:120px'>Slot</div>\
    <input id=file type=file style='left:20px;top:200px;width:300px' \
      onchange=\"log('file ' + this.files[0].name + ' ' + this.files[0].size)\">\
    <label style='position:fixed;left:20px;top:260px'>Pick <input type=file multiple \
      style='display:none' onchange=\"log('files ' + this.files.length)\"></label>";

#[tokio::test]
async fn an_agent_drags_and_gives_files_in_a_frame_apart() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("no headless shell of Playwright's: skipped");
        return Ok(());
    };
    let world = World::start(&browser).await?;
    let address = serve(&[
        (
            "/",
            "<p style='height:60px'>above</p>\
             <iframe style='margin-left:90px;width:600px;height:400px' \
               src='http://b.localhost:{port}/apart'></iframe>\
             <script>const said = []; onmessage = (event) => said.push(event.data);</script>",
        ),
        ("/apart", DRAGGED),
    ])
    .await?;
    let open = json!({ "url": address, "show": false });
    let opened = world.agents.call("one", Operation::Open, open, None).await;
    assert!(opened.is_ok(), "{opened:?}");
    until_apart(&world, 1).await?;
    snapshot(&world, "From").await?;
    let act = |operation, input: serde_json::Value| {
        let agents = &world.agents;
        async move {
            let done = agents.call("one", operation, input, None).await;
            done.map_err(|failure| anyhow::anyhow!("{}: {}", failure.tag, failure.message))
        }
    };
    let said = || async {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let said = world.agents.value("said.splice(0).join(', ')").await;
        said.map_err(|failure| anyhow::anyhow!(failure.message))
    };
    let within = "iframe >> internal:control=enter-frame >> ";
    let at = |id: &str| format!("{within}{id}");

    let drag = json!({ "source": at("#handle"), "target": at("#slot") });
    act(Operation::Drag, drag).await?;
    assert_eq!(said().await?, "let go on slot");
    let drag = json!({ "source": at("#from"), "target": at("#to") });
    act(Operation::Drag, drag).await?;
    assert_eq!(said().await?, "dropped cargo");
    // The page is as before: a click is a click.
    act(Operation::Click, json!({ "locator": at("#handle") })).await?;
    assert_eq!(said().await?, "let go on handle");

    let one = world.home.path().join("one.txt");
    let two = world.home.path().join("two.txt");
    std::fs::write(&one, "12345")?;
    std::fs::write(&two, "1")?;
    let upload = json!({ "locator": at("#file"), "paths": [one] });
    act(Operation::Upload, upload).await?;
    assert_eq!(said().await?, "file one.txt 5");
    let upload = json!({ "locator": at("text=Pick"), "paths": [one, two] });
    act(Operation::Upload, upload).await?;
    assert_eq!(said().await?, "files 2");
    world.server.shutdown().await;
    Ok(())
}

/// What a frame apart logs and asks for is in the snapshot, once, as
/// upstream's Playwright records it.
#[tokio::test]
async fn a_frame_apart_is_in_the_console_and_network_entries() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("no headless shell of Playwright's: skipped");
        return Ok(());
    };
    // The pages, and what upstream's Playwright records of them
    // (`tests/upstream/entries.record.ts`): no thrown error among them.
    let recorded: serde_json::Value =
        serde_json::from_str(include_str!("../fixtures/entries.json"))?;
    let page = |path: &str| -> &'static str {
        let page = recorded["pages"][path].as_str().unwrap_or_default();
        page.to_owned().leak()
    };
    let world = World::start(&browser).await?;
    let pages = [
        ("/", page("/")),
        ("/apart", page("/apart")),
        ("/data", page("/data")),
    ];
    let address = serve(&pages).await?;
    let open = json!({ "url": address, "show": false });
    let opened = world.agents.call("one", Operation::Open, open, None).await;
    assert!(opened.is_ok(), "{opened:?}");
    until_apart(&world, 1).await?;
    let port = address.trim_end_matches('/').rsplit(':').next();
    let port = port.unwrap_or_default();
    let mut page = serde_json::Value::Null;
    for _ in 0..50 {
        let taken = world
            .agents
            .call("one", Operation::Snapshot, json!({}), None)
            .await;
        page = taken.map_err(|failure| anyhow::anyhow!(failure.message))?;
        if page["consoleEntries"].to_string().contains("\"refused\"") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let told = |entries: &str, fields: &[&str]| -> Vec<String> {
        let entries = page[entries].as_array().cloned().unwrap_or_default();
        let line = |entry: &serde_json::Value| {
            let words = fields.iter().map(|field| match &entry[*field] {
                serde_json::Value::String(text) => text.replace(port, "PORT"),
                other => other.to_string(),
            });
            words.collect::<Vec<_>>().join(" ")
        };
        entries.iter().map(line).collect()
    };
    assert_eq!(
        json!(told("consoleEntries", &["level", "text"])),
        recorded["console"]
    );
    assert_eq!(
        json!(told("networkEntries", &["method", "status", "url"])),
        recorded["network"]
    );
    world.server.shutdown().await;
    Ok(())
}

/// A request that fails after its answer began is told twice, both times
/// with its method and address, as upstream's Playwright tells it.
#[tokio::test]
async fn a_request_given_up_after_its_answer_began_is_recorded_as_failed() -> anyhow::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let Some(browser) = installed_browser() else {
        eprintln!("no headless shell of Playwright's: skipped");
        return Ok(());
    };
    let world = World::start(&browser).await?;
    // Half of an answer, and then nothing.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut asked = [0; 4096];
            let _ = socket.read(&mut asked).await;
            let answer = "HTTP/1.1 200 OK\r\naccess-control-allow-origin: *\r\n\
                          content-length: 10\r\n\r\nhalf ";
            let _ = socket.write_all(answer.as_bytes()).await;
            held.push(socket);
        }
    });
    let address = serve(&[(
        "/",
        "<link rel=icon href=data:,><script>const given = new AbortController();\
         fetch(location.hash.slice(1), { signal: given.signal })\
           .then(() => given.abort());</script>",
    )])
    .await?;
    let half = format!("http://127.0.0.1:{port}/half");
    let open = json!({ "url": format!("{address}#{half}"), "show": false });
    let opened = world.agents.call("one", Operation::Open, open, None).await;
    assert!(opened.is_ok(), "{opened:?}");
    let mut told = Vec::new();
    for _ in 0..50 {
        let taken = world
            .agents
            .call("one", Operation::Snapshot, json!({}), None)
            .await;
        let page = taken.map_err(|failure| anyhow::anyhow!(failure.message))?;
        let entries = page["networkEntries"].as_array().cloned();
        told = entries
            .unwrap_or_default()
            .into_iter()
            .filter(|entry| entry["url"] == half.as_str())
            .map(|entry| {
                let (method, status) = (&entry["method"], &entry["status"]);
                format!("{method} {status} {}", entry["errorText"])
            })
            .collect();
        if told.len() >= 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(
        told,
        ["\"GET\" 200 null", "\"GET\" null \"net::ERR_ABORTED\""]
    );
    world.server.shutdown().await;
    Ok(())
}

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

/// A sign-in frame that fills its password and goes to another document while
/// snapshots are taken: whatever a snapshot says, it never says the password.
#[tokio::test]
async fn a_frame_apart_that_keeps_changing_never_shows_its_password() -> anyhow::Result<()> {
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
            "<label>Word <input type=password id=word></label><p>sign in</p>\
             <script>setTimeout(() => { word.value = 'hunter2'; }, 40);\
               setTimeout(() => location.reload(), 120);</script>",
        ),
    ])
    .await?;
    let open = json!({ "url": address, "show": false });
    let opened = world.agents.call("one", Operation::Open, open, None).await;
    assert!(opened.is_ok(), "{opened:?}");
    for _ in 0..15 {
        let taken = world
            .agents
            .call("one", Operation::Snapshot, json!({}), None)
            .await;
        if let Ok(page) = taken {
            let told = page["accessibilityTree"].to_string() + &page["visibleText"].to_string();
            assert!(!told.contains("hunter2"), "{told}");
        }
    }
    world.server.shutdown().await;
    Ok(())
}
