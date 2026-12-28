//! What an agent's calls do in a real browser.

use std::sync::Arc;

use axum::Router;
use axum::response::Html;
use axum::routing::get;
use serde_json::{Value, json};
use talia_preview::browser::{Config, ServerBrowser};
use talia_preview::desktop::Desktop;
use talia_preview::model::{Runtime, Viewport};
use talia_preview::sessions::{Open, Sessions};
use talia_preview::tools::broker::{Ask, Broker, Failure, Host, Operation, Scope};
use talia_prims::{Clock as _, SeededRandom, SystemClock, Uuids};
use tokio::sync::Notify;

use crate::support::{PATIENCE, environment, install, installed_browser, processes_under, site};

pub struct Agents {
    broker: Broker,
    pub sessions: Arc<Sessions>,
}

impl Agents {
    pub async fn call(
        &self,
        session: &str,
        operation: Operation,
        input: Value,
        tab: Option<&str>,
    ) -> Result<Value, Failure> {
        let scope = Scope {
            environment_id: "environment".to_owned(),
            thread_id: "thread".to_owned(),
            provider_session_id: session.to_owned(),
            provider_instance_id: "codex".to_owned(),
        };
        // As the tools do: a call waits as long as its input says.
        let timeout_ms = input.get("timeoutMs").and_then(Value::as_u64);
        let ask = Ask {
            timeout_ms,
            ..Ask::new(operation, input, tab.map(str::to_owned))
        };
        self.broker.invoke(&scope, ask).await.result
    }

    pub async fn status(&self) -> Result<Value, Failure> {
        self.call("one", Operation::Status, json!({}), None).await
    }

    pub async fn value(&self, expression: &str) -> Result<Value, Failure> {
        let input = json!({ "expression": expression });
        self.call("one", Operation::Evaluate, input, None).await
    }
}

/// A browser and the agents' way to it.
pub struct World {
    pub agents: Agents,
    pub server: Arc<ServerBrowser>,
    clock: Arc<SystemClock>,
    pub home: tempfile::TempDir,
}

impl World {
    pub async fn start(browser: &std::path::Path) -> anyhow::Result<Self> {
        let home = tempfile::tempdir()?;
        install(home.path(), browser)?;
        let clock = Arc::new(SystemClock::new());
        let random = Arc::new(SeededRandom::from_text("agent"));
        let uuids = Arc::new(Uuids::new(random, clock.clone()));
        let sessions = Arc::new(Sessions::new(clock.clone(), uuids.clone()));
        let config = Config {
            base_dir: home.path().to_owned(),
            state_dir: home.path().join("userdata"),
            environment: environment(home.path()),
            scopes: Default::default(),
        };
        let server = ServerBrowser::new(
            config,
            sessions.clone(),
            Desktop::new(clock.clone()),
            clock.clone(),
            uuids,
            Arc::new(crate::support::Offline),
        );
        server.start();
        let agents = Agents {
            broker: Broker::new(
                Arc::clone(&server) as Arc<dyn Host>,
                clock.clone(),
                "connection".to_owned(),
            ),
            sessions,
        };
        Ok(Self {
            agents,
            server,
            clock,
            home,
        })
    }
}

#[tokio::test]
async fn an_agent_has_a_limit_of_tabs_and_names_the_one_it_means() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("no headless shell of Playwright's: skipped");
        return Ok(());
    };
    let world = World::start(&browser).await?;
    let agents = &world.agents;
    let another = json!({ "reuseExistingTab": false, "show": false });
    for _ in 0..8 {
        let opened = agents
            .call("one", Operation::Open, another.clone(), None)
            .await;
        assert!(opened.is_ok(), "{opened:?}");
    }
    let ninth = agents
        .call("one", Operation::Open, another.clone(), None)
        .await;
    assert_eq!(
        ninth.err().map(|failure| failure.message),
        Some("Too many server browser tabs are open. Close one with t3_preview_close, or reuse a tabId from preview_status tabs.".to_owned())
    );
    assert_eq!(agents.sessions.list("thread").sessions.len(), 8);
    let guessed = agents.value("1").await;
    assert_eq!(
        guessed.err().map(|failure| failure.message),
        Some("Multiple browser tabs belong to this session. Pass a tabId from preview_open or from the tabs listed by preview_status.".to_owned())
    );
    // Another session has tabs of its own to open.
    let other = agents.call("two", Operation::Open, another, None).await;
    assert!(other.is_ok(), "{other:?}");

    // Not yet idle long enough, then idle too long.
    let now = world.clock.now_millis();
    world.server.close_idle(now + 29 * 60_000).await;
    assert_eq!(agents.sessions.list("thread").sessions.len(), 9);
    world.server.close_idle(now + 31 * 60_000).await;
    assert_eq!(agents.sessions.list("thread").sessions.len(), 0);
    world.server.shutdown().await;
    Ok(())
}

/// Says in its title that the windows it opened while it loaded were closed.
async fn opening() -> anyhow::Result<String> {
    const PAGE: &str = "<!doctype html><title>waiting</title><script>\
        const opened = window.open('/other');\
        window.open('/other', '_blank', 'noopener');\
        setInterval(() => { if (opened.closed) document.title = 'refused' }, 20)\
        </script>";
    let router = Router::new()
        .route("/", get(|| async { Html(PAGE) }))
        .route("/other", get(|| async { Html("<title>other</title>") }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    Ok(format!("http://{address}/"))
}

/// The native app opens the page of a file so: a person's tab, not shown.
#[tokio::test]
async fn a_page_held_out_of_sight_is_no_agents_opens_no_tab_and_ends_unwatched()
-> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("no headless shell of Playwright's: skipped");
        return Ok(());
    };
    let world = World::start(&browser).await?;
    let agents = &world.agents;
    let held = agents.sessions.open(Open {
        thread_id: "thread".to_owned(),
        url: Some(opening().await?),
        viewport: None,
        profile_id: None,
        runtime: Some(Runtime::Server),
        color_scheme: None,
        zoom_factor: None,
        reveal: Some(false),
        headless: false,
        automation_owner: None,
        opener_tab_id: None,
    })?;
    let listed = || agents.sessions.list("thread").sessions;
    tokio::time::timeout(PATIENCE, async {
        while !format!("{:?}", listed()).contains("refused") {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .map_err(|_| anyhow::anyhow!("its windows were not closed: {:?}", listed()))?;
    assert_eq!(listed().len(), 1, "{:?}", listed());

    let status = agents.status().await;
    let status = status.map_err(|failure| anyhow::anyhow!(failure.message))?;
    assert_eq!(status["tabId"], Value::Null, "{status}");
    let named = agents
        .call("one", Operation::Snapshot, json!({}), Some(&held.tab_id))
        .await;
    assert!(named.is_err(), "{named:?}");

    // Nobody watches it: not long enough, then too long.
    let now = world.clock.now_millis();
    world.server.close_idle(now + 4 * 60_000).await;
    assert_eq!(listed().len(), 1);
    world.server.close_idle(now + 6 * 60_000).await;
    assert_eq!(listed().len(), 0);
    world.server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn tabs_opened_together_get_their_pages_in_turn_and_miss_nothing() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("no headless shell of Playwright's: skipped");
        return Ok(());
    };
    let world = World::start(&browser).await?;
    let agents = &world.agents;
    // As a client does that brings its tabs back.
    let mut asked = Vec::new();
    for _ in 0..6 {
        let tab = Open {
            thread_id: "thread".to_owned(),
            runtime: Some(Runtime::Server),
            ..Open::default()
        };
        asked.push(agents.sessions.open(tab)?.tab_id);
    }
    // Changed before it has a page.
    let last = asked.last().map_or("", String::as_str);
    let narrow = Viewport::Freeform {
        width: 390,
        height: 844,
    };
    agents.sessions.resize("thread", last, narrow)?;

    // A call that names a tab makes its page at once, so the pages are
    // waited for before any call.
    let input = json!({ "expression": "innerWidth" });
    tokio::time::timeout(PATIENCE, async {
        let made = |tab: &String| world.server.existing("thread", tab).is_some();
        while !asked.iter().all(made) {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        loop {
            let width = agents.call("one", Operation::Evaluate, input.clone(), Some(last));
            if width.await.is_ok_and(|width| width == 390) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await?;
    let status = agents
        .call("one", Operation::Status, json!({}), Some(last))
        .await
        .map_err(|failure| anyhow::anyhow!(failure.message))?;
    let listed: Vec<&str> = status["tabs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|tab| tab["tabId"].as_str())
        .collect();
    assert_eq!(listed, asked);
    world.server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn what_follows_a_navigation_not_waited_for_reads_the_new_page() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("no headless shell of Playwright's: skipped");
        return Ok(());
    };
    // Its second page is answered when the test says so.
    let gate = Arc::new(Notify::new());
    let held = Arc::clone(&gate);
    let router = Router::new()
        .route("/", get(|| async { Html("<title>quick</title>") }))
        .route(
            "/slow",
            get(move || async move {
                held.notified().await;
                Html("<title>slow</title>")
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let page = format!("http://{}/", listener.local_addr()?);
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let world = World::start(&browser).await?;
    let agents = &world.agents;
    let opened = agents
        .call("one", Operation::Open, json!({ "url": page }), None)
        .await;
    assert!(opened.is_ok(), "{opened:?}");
    let slow = json!({ "url": format!("{page}slow"), "readiness": "none" });
    let sent = agents.call("one", Operation::Navigate, slow, None).await;
    assert!(sent.is_ok(), "{sent:?}");
    let (read, ()) = tokio::join!(agents.value("location.pathname"), async {
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
        gate.notify_one();
    });
    assert_eq!(read, Ok(json!("/slow")));
    world.server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn an_agent_opens_reads_and_drives_a_tab() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("no headless shell of Playwright's: skipped");
        return Ok(());
    };
    let world = World::start(&browser).await?;
    let (agents, server, home) = (&world.agents, &world.server, &world.home);
    let page = site().await?;

    let opened = agents
        .call("one", Operation::Open, json!({ "url": page }), None)
        .await
        .map_err(|failure| anyhow::anyhow!(failure.message))?;
    assert_eq!(opened["url"], page.as_str(), "{opened}");
    assert_eq!(opened["title"], "first");
    assert_eq!(opened["loading"], false);
    assert_eq!(opened["visible"], false);
    assert_eq!(opened["control"]["owner"], "agent");
    assert_eq!(opened["control"]["ownedByCaller"], true);
    assert_eq!(opened["tabs"].as_array().map(Vec::len), Some(1));
    let tab = opened["tabId"].as_str().unwrap_or_default().to_owned();
    // The web app is asked to show it.
    let session = agents.sessions.get("thread", &tab);
    assert!(session.is_some_and(|it| it.reveal == Some(true) && it.headless == Some(true)));

    assert_eq!(agents.value("document.title").await, Ok(json!("first")));
    assert_eq!(
        agents.value("await Promise.resolve(41 + 1)").await,
        Ok(json!(42))
    );
    assert_eq!(agents.value("undefined").await, Ok(Value::Null));
    assert_eq!(agents.value("0 / 0").await, Ok(json!("NaN")));
    let thrown = agents.value("throw new Error('broken')").await;
    let said = thrown.err().map(|failure| failure.message);
    assert!(
        said.as_deref().is_some_and(|said| {
            said.starts_with("Preview automation evaluate failed: Error: broken")
        }),
        "{said:?}"
    );
    let large = agents.value("'x'.repeat(70000)").await;
    assert_eq!(
        large.err().map(|failure| failure.tag),
        Some("PreviewAutomationResultTooLargeError".to_owned())
    );

    let second = format!("{page}second");
    let moved = agents
        .call("one", Operation::Navigate, json!({ "url": second }), None)
        .await
        .map_err(|failure| anyhow::anyhow!(failure.message))?;
    assert_eq!(moved["title"], "second", "{moved}");
    assert_eq!(moved["url"], second.as_str());

    let preset = json!({ "mode": "preset", "preset": "iphone-se" });
    let resized = agents.call("one", Operation::Resize, preset, None).await;
    assert_eq!(
        resized.map(|answer| answer["viewport"].clone()),
        Ok(json!({ "width": 375, "height": 667 }))
    );
    assert_eq!(agents.value("innerWidth").await, Ok(json!(375)));
    let dark = json!({ "colorScheme": "dark" });
    let set = agents
        .call("one", Operation::SetColorScheme, dark, None)
        .await;
    assert!(set.is_ok(), "{set:?}");
    assert_eq!(
        agents
            .value("matchMedia('(prefers-color-scheme: dark)').matches")
            .await,
        Ok(json!(true))
    );

    // Another agent reads the tab and may not act on it.
    let other = agents
        .call("two", Operation::Status, json!({}), Some(&tab))
        .await;
    assert_eq!(
        other.map(|status| status["control"]["ownedByCaller"].clone()),
        Ok(json!(false))
    );
    let input = json!({ "expression": "1" });
    let refused = agents
        .call("two", Operation::Evaluate, input, Some(&tab))
        .await;
    assert_eq!(
        refused.err().map(|failure| failure.message),
        Some(
            "This browser tab belongs to another agent session or a human. Open your own tab."
                .to_owned()
        )
    );

    // A dialog holds the page until it is answered.
    let asked = agents
        .value("setTimeout(() => { document.title = confirm('sure?') ? 'yes' : 'no' }, 0)")
        .await;
    assert!(asked.is_ok(), "{asked:?}");
    let mut dialog = Value::Null;
    for _ in 0..200 {
        dialog = agents
            .status()
            .await
            .map_err(|f| anyhow::anyhow!(f.message))?["dialog"]
            .clone();
        if !dialog.is_null() {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(dialog["message"], "sure?");
    let waiting = agents.value("1").await;
    assert_eq!(
        waiting.err().map(|failure| failure.message),
        Some(
            "A browser dialog is pending. Read preview_status and resolve it with preview_dialog."
                .to_owned()
        )
    );
    let answered = agents
        .call("one", Operation::Dialog, json!({ "accept": true }), None)
        .await
        .map_err(|failure| anyhow::anyhow!(failure.message))?;
    assert_eq!(answered["dialog"], Value::Null);
    assert_eq!(agents.value("document.title").await, Ok(json!("yes")));

    // Nothing listens here: the port was just given back.
    let closed = std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?;
    let nowhere = format!("http://{closed}/");
    let nowhere = nowhere.as_str();
    let failed = agents
        .call("one", Operation::Navigate, json!({ "url": nowhere }), None)
        .await;
    assert_eq!(
        failed.err().map(|failure| failure.message),
        Some(format!(
            "Preview automation navigate failed: Navigation to {nowhere} failed: ERR_CONNECTION_REFUSED"
        ))
    );
    let status = agents
        .status()
        .await
        .map_err(|f| anyhow::anyhow!(f.message))?;
    assert_eq!(
        status["loadError"]["description"], "ERR_CONNECTION_REFUSED",
        "{status}"
    );
    assert_eq!(status["url"], nowhere);

    // A tab that cannot be opened is not left behind.
    let input = json!({ "url": nowhere, "reuseExistingTab": false });
    let failed = agents.call("one", Operation::Open, input, None).await;
    assert_eq!(
        failed.err().map(|failure| failure.message),
        Some(format!(
            "Preview automation open failed: page.goto: net::ERR_CONNECTION_REFUSED at {nowhere}"
        ))
    );
    assert_eq!(agents.sessions.list("thread").sessions.len(), 1);

    let closed = agents
        .call("one", Operation::Close, json!({}), Some(&tab))
        .await;
    assert_eq!(closed, Ok(json!({})));
    assert!(agents.sessions.list("thread").sessions.is_empty());
    let status = agents
        .status()
        .await
        .map_err(|f| anyhow::anyhow!(f.message))?;
    assert_eq!(status["tabId"], Value::Null);

    server.shutdown().await;
    assert!(server.is_idle().await);
    assert_eq!(processes_under(home.path()), Vec::<u32>::new());
    Ok(())
}

/// A page with a password, a frame of its own site and a button.
const FORM: &str = "<!doctype html><title>form</title>\
    <h1>Sign in</h1>\
    <label>Secret <input type=password value=hunter2></label>\
    <p>Your word is hunter2, kept.</p>\
    <button onclick=\"console.log('pressed it')\">Press</button>\
    <iframe title=inner srcdoc='<a href=\"/next\">within</a>'></iframe>";

#[tokio::test]
async fn an_agent_reads_a_page_without_its_passwords() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("no headless shell of Playwright's: skipped");
        return Ok(());
    };
    let world = World::start(&browser).await?;
    let agents = &world.agents;
    let app = Router::new().route("/", get(|| async { Html(FORM) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = format!("http://{}/", listener.local_addr()?);
    tokio::spawn(async move { axum::serve(listener, app).await });
    let open = json!({ "url": address, "show": false });
    let opened = agents.call("one", Operation::Open, open, None).await;
    assert!(opened.is_ok(), "{opened:?}");
    agents
        .value("document.querySelector('button').click()")
        .await
        .map_err(|failure| anyhow::anyhow!(failure.message))?;

    let page = agents
        .call("one", Operation::Snapshot, json!({}), None)
        .await
        .map_err(|failure| anyhow::anyhow!(failure.message))?;
    assert_eq!(page["title"], "form");
    assert_eq!(page["loading"], false);
    let tree = page["accessibilityTree"].as_str().unwrap_or_default();
    assert!(
        tree.contains("heading \"Sign in\" [level=1] [ref=t3-"),
        "{tree}"
    );
    assert!(tree.contains("button \"Press\""), "{tree}");
    // The frame's elements stand under it, with refs of their own.
    assert!(tree.contains("link \"within\""), "{tree}");
    assert!(tree.contains("-f1e"), "{tree}");
    assert!(!tree.contains("hunter2"), "{tree}");
    let visible = page["visibleText"].as_str().unwrap_or_default();
    assert!(
        visible.contains("Your word is ••••••••, kept."),
        "{visible}"
    );
    assert!(
        page["consoleEntries"].to_string().contains("pressed it"),
        "{page}"
    );
    assert!(
        page["networkEntries"].to_string().contains(&address),
        "{page}"
    );
    assert_eq!(page["screenshot"]["mimeType"], "image/png");
    assert_eq!(page["screenshot"]["width"], 1280);
    assert!(
        page["screenshot"]["data"]
            .as_str()
            .is_some_and(|data| data.starts_with("iVBOR"))
    );

    let small = json!({ "pixelsRequired": false });
    let page = agents
        .call("one", Operation::Snapshot, small, None)
        .await
        .map_err(|failure| anyhow::anyhow!(failure.message))?;
    assert_eq!(page["screenshot"], json!({ "width": 1280, "height": 800 }));
    world.server.shutdown().await;
    Ok(())
}
