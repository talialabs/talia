//! Which tabs the app draws and what is said of the others, against
//! upstream's `ServerBrowser` (`tests/upstream/desktop_choice.record.ts`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use talia_preview::browser::{Config, ServerBrowser};
use talia_preview::desktop::{Desktop, Line};
use talia_preview::model::{EventBody, Runtime};
use talia_preview::sessions::{Open, Sessions};
use talia_preview::tools::broker::{Ask, Broker, Failure, Host, Operation, Scope};
use talia_prims::{ManualClock, SeededRandom, Uuids};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::task::JoinHandle;

use crate::support::{Offline, PATIENCE, app_page, environment, install, installed_browser};

/// The app: it answers for its pages and keeps what else it was told.
#[derive(Default)]
struct Told {
    pages: usize,
    released: Vec<String>,
    /// Its pages are only on their way.
    loads: bool,
    /// Each time it was said whether the pickers of a page are the server's to answer.
    pickers: Vec<bool>,
    /// Where downloads are to go.
    folder: String,
}

fn be_the_app(desktop: &Arc<Desktop>) -> (Arc<Line>, Arc<Mutex<Told>>) {
    let (line, mut messages) = desktop.connect().expect("the only app");
    let (line, told) = (Arc::new(line), Arc::new(Mutex::new(Told::default())));
    let (answering, telling) = (Arc::clone(&line), Arc::clone(&told));
    tokio::spawn(async move {
        while let Some(text) = messages.recv().await {
            let mut message: Value = serde_json::from_str(&text).expect("JSON");
            match message["type"].as_str() {
                Some("cdp") => {
                    let asked = message["message"].as_str().unwrap_or_default();
                    let (method, mut answer) = app_page(asked).expect("an answer");
                    if telling.lock().expect("told").loads {
                        answer = answer.replace("complete", "loading");
                    }
                    let asked: Value = serde_json::from_str(asked).expect("JSON");
                    let given = &asked["params"];
                    let mut told = telling.lock().expect("told");
                    match method.as_str() {
                        "Target.getTargets" => told.pages += 1,
                        "Page.setInterceptFileChooserDialog" => {
                            told.pickers.push(given["enabled"] == true);
                        }
                        "Browser.setDownloadBehavior" => {
                            let folder = given["downloadPath"].as_str().unwrap_or_default();
                            folder.clone_into(&mut told.folder);
                        }
                        _ => {}
                    }
                    drop(told);
                    message["message"] = answer.into();
                    assert!(answering.hear(&message.to_string()));
                }
                Some("release") => {
                    let tab = message["tabId"].as_str().unwrap_or_default().to_owned();
                    telling.lock().expect("told").released.push(tab);
                }
                _ => {}
            }
        }
    });
    (line, told)
}

struct World {
    clock: Arc<ManualClock>,
    sessions: Arc<Sessions>,
    desktop: Arc<Desktop>,
    server: Arc<ServerBrowser>,
    broker: Arc<Broker>,
    _home: tempfile::TempDir,
}

impl World {
    fn start(name: &str, browser: Option<&std::path::Path>) -> anyhow::Result<Self> {
        let home = tempfile::tempdir()?;
        if let Some(browser) = browser {
            install(home.path(), browser)?;
        }
        let clock = Arc::new(ManualClock::at(0));
        let uuids = Arc::new(Uuids::new(
            Arc::new(SeededRandom::from_text(name)),
            clock.clone(),
        ));
        let sessions = Arc::new(Sessions::new(clock.clone(), uuids.clone()));
        let desktop = Desktop::new(clock.clone());
        let config = Config {
            base_dir: home.path().to_owned(),
            state_dir: home.path().join("userdata"),
            environment: environment(home.path()),
            scopes: Default::default(),
        };
        let server = ServerBrowser::new(
            config,
            sessions.clone(),
            desktop.clone(),
            clock.clone(),
            uuids,
            Arc::new(Offline),
        );
        server.start();
        let broker = Arc::new(Broker::new(
            Arc::clone(&server) as Arc<dyn Host>,
            clock.clone(),
            "connection".to_owned(),
        ));
        Ok(Self {
            clock,
            sessions,
            desktop,
            server,
            broker,
            _home: home,
        })
    }

    fn open(&self) -> anyhow::Result<String> {
        let opened = self.sessions.open(Open {
            thread_id: "thread-1".to_owned(),
            runtime: Some(Runtime::Server),
            ..Open::default()
        })?;
        Ok(opened.tab_id)
    }

    /// A status of a tab, or a call that needs its page.
    fn ask(&self, status: bool, tab: String) -> JoinHandle<Result<Value, Failure>> {
        let (operation, input) = if status {
            (Operation::Status, json!({}))
        } else {
            (Operation::Open, json!({ "show": false }))
        };
        let ask = Ask {
            timeout_ms: Some(60_000),
            ..Ask::new(operation, input, Some(tab))
        };
        let scope = Scope {
            environment_id: "environment-1".to_owned(),
            thread_id: "thread-1".to_owned(),
            provider_session_id: "agent".to_owned(),
            provider_instance_id: "codex".to_owned(),
        };
        let broker = Arc::clone(&self.broker);
        tokio::spawn(async move { broker.invoke(&scope, ask).await.result })
    }

    async fn settle(&self) {
        self.clock.advance(Duration::ZERO).await;
    }
}

/// Waits for what takes real time: a disk, a browser.
async fn until(what: &str, mut done: impl FnMut() -> bool) -> anyhow::Result<()> {
    let waiting = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(PATIENCE, waiting)
        .await
        .map_err(|_| anyhow::anyhow!("never: {what}"))
}

async fn compare(scenario: &Value) -> anyhow::Result<()> {
    let name = scenario["name"].as_str().unwrap_or_default();
    // Without one the tabs the app did not take have no page to ask about.
    let browser = installed_browser();
    let world = World::start(name, browser.as_deref())?;
    let World {
        clock,
        sessions,
        desktop,
        server,
        ..
    } = &world;
    let app = (scenario["app"] == true).then(|| be_the_app(desktop));
    let mut events = sessions.subscribe();
    let mut tabs: Vec<String> = Vec::new();
    let mut asked = Vec::new();
    let mut own = false;
    for (index, expected) in scenario["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let step = &expected["step"];
        let of = usize::try_from(step["tab"].as_u64().unwrap_or(0))?;
        let tab = |tabs: &[String]| tabs[of].clone();
        match step["do"].as_str().unwrap_or_default() {
            "open" => {
                tabs.push(world.open()?);
            }
            "advance" => {
                let ms = step["ms"].as_u64().unwrap_or(0);
                clock.advance(Duration::from_millis(ms)).await;
            }
            "say" => {
                let mut said = step.clone();
                said["threadId"] = "thread-1".into();
                said["tabId"] = tab(&tabs).into();
                let (line, _) = app.as_ref().expect("an app");
                assert!(line.hear(&said.to_string()));
            }
            _ => {
                asked.push((index, world.ask(step["do"] == "status", tab(&tabs))));
            }
        }
        clock.advance(Duration::ZERO).await;
        let mut published = Vec::new();
        while let Ok(event) = events.try_recv() {
            let (kind, snapshot) = match event.body {
                EventBody::Opened { snapshot } => ("opened", snapshot),
                EventBody::Resized { snapshot, .. } => ("resized", snapshot),
                _ => continue,
            };
            published.push(json!({
                "type": kind,
                "tab": tabs.iter().position(|tab| *tab == event.tab_id),
                "headless": snapshot.headless,
            }));
        }
        assert_eq!(json!(published), expected["events"], "{name}, step {index}");
        let wanted = expected["pages"].as_array().into_iter().flatten();
        let (ours, own_pages): (Vec<_>, Vec<_>) = wanted.partition(|page| **page == "app");
        let released: Vec<String> = (expected["released"].as_array().into_iter().flatten())
            .filter_map(|tab| tabs.get(usize::try_from(tab.as_u64()?).ok()?).cloned())
            .collect();
        if let Some((_, told)) = &app {
            // A tab that is let go of is tidied up on the disk first.
            let done = || {
                let told = told.lock().expect("told");
                told.pages >= ours.len() && told.released.len() >= released.len()
            };
            until(&format!("{name}, step {index}"), done).await?;
            world.settle().await;
            let told = std::mem::take(&mut *told.lock().expect("told"));
            assert_eq!(told.pages, ours.len(), "{name}, step {index}");
            assert_eq!(told.released, released, "{name}, step {index}");
        }
        if !own_pages.is_empty() {
            own = true;
            if browser.is_some() {
                let made = || server.existing("thread-1", &tab(&tabs)).is_some();
                until("the browser's page", made).await?;
            }
        }
        for status in expected["statuses"].as_array().into_iter().flatten() {
            let at = asked
                .iter()
                .position(|(step, _)| status["step"].as_u64() == u64::try_from(*step).ok());
            let (step, asking) = asked.swap_remove(at.expect("it was asked"));
            if own && browser.is_none() {
                asking.abort();
                continue;
            }
            // The browser's own time, which no clock of ours moves.
            let answer = tokio::time::timeout(PATIENCE, asking).await??;
            let answer = answer.map_err(|error| anyhow::anyhow!("{error:?}"))?;
            let said = json!({
                "step": step,
                "visible": answer["visible"],
                "profileWarning": answer["profileWarning"],
            });
            assert_eq!(&said, status, "{name}, step {index}");
        }
    }
    server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn the_app_gets_the_tabs_upstreams_gets() -> anyhow::Result<()> {
    let recorded: Vec<Value> =
        serde_json::from_str(include_str!("../fixtures/desktop_choice.json"))?;
    assert!(!recorded.is_empty());
    for scenario in &recorded {
        compare(scenario).await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_page_that_nobody_is_to_see_is_not_the_apps() -> anyhow::Result<()> {
    let world = World::start("hidden", None)?;
    let (_line, mut messages) = world.desktop.connect().expect("the only app");
    let tab = world.sessions.open(Open {
        thread_id: "thread-1".to_owned(),
        runtime: Some(Runtime::Server),
        reveal: Some(false),
        ..Open::default()
    })?;
    // At once, and not after the time that an app has.
    let is_the_servers = || {
        let session = world.sessions.get("thread-1", &tab.tab_id);
        session.is_none_or(|session| session.headless == Some(true))
    };
    world.settle().await;
    until("the server takes it", is_the_servers).await?;
    assert!(messages.try_recv().is_err());
    Ok(())
}

/// talia's own: the native app keeps a tab with the server's browser, whose sign-ins it has.
#[tokio::test]
async fn a_tab_that_is_to_stay_with_the_server_is_not_the_apps() -> anyhow::Result<()> {
    let world = World::start("stays", None)?;
    let (_line, mut messages) = world.desktop.connect().expect("the only app");
    let mut events = world.sessions.subscribe();
    let tab = world.sessions.open(Open {
        thread_id: "thread-1".to_owned(),
        runtime: Some(Runtime::Server),
        headless: true,
        ..Open::default()
    })?;
    assert_eq!(tab.headless, Some(true));
    let asked = world.ask(false, tab.tab_id);
    world.settle().await;
    // Longer than the app is given for a tab of its.
    world.clock.advance(Duration::from_secs(11)).await;
    let mut told = 0;
    while let Ok(event) = events.try_recv() {
        told += usize::from(matches!(event.body, EventBody::Opened { .. }));
    }
    assert_eq!(told, 1, "it is not told of the tab again and again");
    assert!(messages.try_recv().is_err());
    asked.abort();
    Ok(())
}

/// The app signs in anew: its connection ends, and the next one is there a
/// moment later. The tab that it was just told of is not the server's for that.
#[tokio::test]
async fn an_app_that_leaves_for_a_moment_still_gets_the_tab() -> anyhow::Result<()> {
    for is_opened_first in [true, false] {
        let world = World::start("a moment", None)?;
        let (line, _messages) = world.desktop.connect().expect("the only app");
        let opened = is_opened_first.then(|| world.open()).transpose()?;
        world.settle().await;
        drop(line);
        world.settle().await;
        let tab = opened.map_or_else(|| world.open(), Ok)?;
        world.clock.advance(Duration::from_millis(2900)).await;
        let is_headless = || {
            let session = world.sessions.get("thread-1", &tab);
            session.and_then(|session| session.headless)
        };
        assert_eq!(is_headless(), None, "opened first: {is_opened_first}");

        let (line, _told) = be_the_app(&world.desktop);
        assert!(line.hear(&attached(&tab).to_string()));
        let is_there = || world.server.existing("thread-1", &tab).is_some();
        until("the server drives the app's page", is_there).await?;
        assert_eq!(is_headless(), None);
    }
    Ok(())
}

#[tokio::test]
async fn an_app_that_stays_away_leaves_the_tab_to_the_server() -> anyhow::Result<()> {
    let world = World::start("away", None)?;
    let (line, _messages) = world.desktop.connect().expect("the only app");
    let first = world.open()?;
    world.settle().await;
    drop(line);
    world.settle().await;
    let is_the_servers = |tab: &str| {
        let session = world.sessions.get("thread-1", tab);
        session.is_none_or(|session| session.headless == Some(true))
    };
    assert!(!is_the_servers(&first));
    world.clock.advance(Duration::from_secs(3)).await;
    until("the server takes it", || is_the_servers(&first)).await?;
    // From then on nothing is waited for.
    let next = world.open()?;
    until("the server takes the next at once", || {
        is_the_servers(&next)
    })
    .await
}

fn attached(tab: &str) -> Value {
    json!({ "type": "attached", "threadId": "thread-1", "tabId": tab })
}

/// Answers for the page up to where its size is asked for, and gives that.
async fn up_to_the_size(line: &Line, messages: &mut UnboundedReceiver<String>) -> Value {
    loop {
        let text = messages.recv().await.expect("the server asks on");
        let mut message: Value = serde_json::from_str(&text).expect("JSON");
        let Some(asked) = message["message"].as_str().map(str::to_owned) else {
            continue;
        };
        message["message"] = app_page(&asked).expect("an answer").1.into();
        if asked.contains("innerWidth") {
            return message;
        }
        assert!(line.hear(&message.to_string()));
    }
}

/// How long the size is waited for while a tab is made.
const SIZE_READ: Duration = Duration::from_secs(1);

#[tokio::test]
async fn a_size_that_comes_late_is_told_by_the_next_status() -> anyhow::Result<()> {
    let world = World::start("late size", None)?;
    let (line, mut messages) = world.desktop.connect().expect("the only app");
    let tab = world.open()?;
    world.settle().await;
    assert!(line.hear(&attached(&tab).to_string()));
    // Not said while the tab is made.
    drop(up_to_the_size(&line, &mut messages).await);
    world.clock.advance(SIZE_READ).await;
    let made = || {
        // The rest that is asked is answered.
        while let Ok(text) = messages.try_recv() {
            let mut message: Value = serde_json::from_str(&text).expect("JSON");
            if let Some(asked) = message["message"].as_str().map(str::to_owned) {
                assert!(!asked.contains("innerWidth"), "asked for the size again");
                message["message"] = app_page(&asked).expect("an answer").1.into();
                assert!(line.hear(&message.to_string()));
            }
        }
        world.server.existing("thread-1", &tab).is_some()
    };
    until("the tab", made).await?;

    let first = world.ask(true, tab.clone());
    let size = up_to_the_size(&line, &mut messages).await;
    // The title is waited for as long.
    world.clock.advance(Duration::from_millis(250)).await;
    let first = first.await?.map_err(|error| anyhow::anyhow!("{error:?}"))?;
    assert_eq!(first["viewport"], Value::Null);
    assert!(line.hear(&size.to_string()));
    world.settle().await;
    let next = world.ask(true, tab.clone());
    world.clock.advance(Duration::from_millis(250)).await;
    let next = next.await?.map_err(|error| anyhow::anyhow!("{error:?}"))?;
    assert_eq!(next["viewport"], json!({ "width": 1000, "height": 600 }));
    Ok(())
}

#[tokio::test]
async fn a_tab_lost_as_it_is_made_is_taken_up_again() -> anyhow::Result<()> {
    let world = World::start("lost", None)?;
    let (line, mut messages) = world.desktop.connect().expect("the only app");
    let tab = world.open()?;
    world.settle().await;
    assert!(line.hear(&attached(&tab).to_string()));
    let last = up_to_the_size(&line, &mut messages).await;
    // The last answer is read, and the page is gone already.
    assert!(line.hear(&last.to_string()));
    let mut lost = attached(&tab);
    lost["type"] = "detached".into();
    assert!(line.hear(&lost.to_string()));
    let gone = || world.server.existing("thread-1", &tab).is_none();
    world.settle().await;
    until("the lost page is let go of", gone).await?;

    assert!(line.hear(&attached(&tab).to_string()));
    let asked = world.ask(false, tab.clone());
    let size = up_to_the_size(&line, &mut messages).await;
    assert!(line.hear(&size.to_string()));
    let answering = async {
        loop {
            let size = up_to_the_size(&line, &mut messages).await;
            assert!(line.hear(&size.to_string()));
        }
    };
    let answer = tokio::select! {
        answer = tokio::time::timeout(PATIENCE, asked) => answer??,
        () = answering => unreachable!(),
    };
    let answer = answer.map_err(|error| anyhow::anyhow!("{error:?}"))?;
    assert_eq!(answer["visible"], true);
    assert!(world.sessions.get("thread-1", &tab).is_some());
    Ok(())
}

/// Four agents' eight tabs each, all in the app, the first one on screen.
async fn fill(world: &World, line: &Line) -> anyhow::Result<Vec<String>> {
    let mut tabs = Vec::new();
    for number in 0..32 {
        let opened = world.sessions.open(Open {
            thread_id: "thread-1".to_owned(),
            runtime: Some(Runtime::Server),
            automation_owner: Some(format!("agent-{}", number / 8)),
            ..Open::default()
        })?;
        let tab = opened.tab_id;
        world.settle().await;
        assert!(line.hear(&attached(&tab).to_string()));
        let made = || world.server.existing("thread-1", &tab).is_some();
        until("a tab", made).await?;
        let mut shown = attached(&tab);
        shown["type"] = "shown".into();
        shown["shown"] = (number == 0).into();
        assert!(line.hear(&shown.to_string()));
        tabs.push(tab);
        world.clock.advance(Duration::from_secs(1)).await;
    }
    Ok(tabs)
}

/// An agent opens a tab of its own.
fn one_more(world: &World, agent: &str) -> JoinHandle<Result<Value, Failure>> {
    opens(
        world,
        agent,
        json!({ "show": false, "reuseExistingTab": false }),
    )
}

fn opens(world: &World, agent: &str, input: Value) -> JoinHandle<Result<Value, Failure>> {
    let ask = Ask {
        timeout_ms: Some(60_000),
        ..Ask::new(Operation::Open, input, None)
    };
    let scope = Scope {
        environment_id: "environment-1".to_owned(),
        thread_id: "thread-1".to_owned(),
        provider_session_id: agent.to_owned(),
        provider_instance_id: "codex".to_owned(),
    };
    let broker = Arc::clone(&world.broker);
    tokio::spawn(async move { broker.invoke(&scope, ask).await.result })
}

/// The app takes the tab that is being opened; its id.
async fn taken(
    world: &World,
    line: &Line,
    tabs: &[String],
    opening: JoinHandle<Result<Value, Failure>>,
) -> anyhow::Result<String> {
    let mut newest = None;
    until("the new session", || {
        let list = world.sessions.list("thread-1").sessions;
        let mut ids = list.iter().map(|session| session.tab_id.clone());
        newest = ids.find(|tab| !tabs.contains(tab));
        newest.is_some()
    })
    .await?;
    let newest = newest.expect("just found");
    assert!(line.hear(&attached(&newest).to_string()));
    let opened = tokio::time::timeout(PATIENCE, opening).await??;
    let opened = opened.map_err(|error| anyhow::anyhow!("{error:?}"))?;
    assert_eq!(opened["tabId"], newest.as_str());
    Ok(newest)
}

/// The server is full with 32. Of the agents' tabs left for half an hour, the
/// one left longest goes, but none that is on screen.
#[tokio::test]
async fn a_tab_left_in_the_app_makes_room_for_an_agent() -> anyhow::Result<()> {
    let world = World::start("full", None)?;
    let (line, _told) = be_the_app(&world.desktop);
    let tabs = fill(&world, &line).await?;
    let there = |tab: &String| world.sessions.get("thread-1", tab).is_some();

    // None is left for long enough.
    let refused = tokio::time::timeout(PATIENCE, one_more(&world, "agent")).await??;
    assert!(refused.is_err());
    assert!(tabs.iter().all(there));

    world.clock.advance(Duration::from_secs(30 * 60)).await;
    let opening = one_more(&world, "agent");
    until("room", || !there(&tabs[1])).await?;
    taken(&world, &line, &tabs, opening).await?;
    let gone: Vec<_> = tabs.iter().filter(|tab| !there(tab)).collect();
    assert_eq!(gone, [&tabs[1]]);
    Ok(())
}

/// What the app has lost has no page, and takes no place.
#[tokio::test]
async fn a_tab_the_app_lost_takes_no_place() -> anyhow::Result<()> {
    let world = World::start("lost places", None)?;
    let (line, _told) = be_the_app(&world.desktop);
    let mut tabs = fill(&world, &line).await?;
    for tab in &tabs {
        let mut lost = attached(tab);
        lost["type"] = "detached".into();
        assert!(line.hear(&lost.to_string()));
    }
    let gone = || (tabs.iter()).all(|tab| world.server.existing("thread-1", tab).is_none());
    until("the lost pages are let go of", gone).await?;

    // Neither the server's places are taken nor those of the agent.
    let opening = one_more(&world, "agent-0");
    let newest = taken(&world, &line, &tabs, opening).await?;
    tabs.push(newest);
    let there = |tab: &String| world.sessions.get("thread-1", tab).is_some();
    assert!(tabs.iter().all(there));
    Ok(())
}

/// The app loads the address itself: the agent is answered when that is over,
/// and is told when it failed.
#[tokio::test]
async fn an_agent_is_answered_when_the_app_has_loaded_the_page() -> anyhow::Result<()> {
    let world = World::start("first load", None)?;
    let (line, told) = be_the_app(&world.desktop);
    told.lock().expect("told").loads = true;
    let url = "http://localhost:5173/desk";
    // Its beginning is not heard when the app was faster than the server.
    for (fails, is_heard) in [(false, true), (true, true), (false, false), (true, false)] {
        let input = json!({ "url": url, "show": false, "reuseExistingTab": false });
        let before: Vec<String> = { world.sessions.list("thread-1").sessions.into_iter() }
            .map(|session| session.tab_id)
            .collect();
        let opening = opens(&world, "agent", input);
        let mut new = None;
        until("the new session", || {
            let list = world.sessions.list("thread-1").sessions;
            new = { list.into_iter().map(|session| session.tab_id) }
                .find(|tab| !before.contains(tab));
            new.is_some()
        })
        .await?;
        let tab = new.expect("just found");
        assert!(line.hear(&attached(&tab).to_string()));
        let made = || world.server.existing("thread-1", &tab).is_some();
        until("the tab", made).await?;
        let says = |method: &str, params: Value| {
            let event = json!({ "method": method, "params": params, "sessionId": "session" });
            let mut said = attached(&tab);
            said["type"] = "cdp".into();
            said["message"] = event.to_string().into();
            assert!(line.hear(&said.to_string()));
        };
        let request = json!({
            "requestId": "load", "loaderId": "load", "frameId": "main", "type": "Document",
            "request": { "url": url, "method": "GET" },
        });
        if is_heard {
            says("Network.requestWillBeSent", request);
        }
        world.settle().await;
        assert!(!opening.is_finished(), "answered before the page was there");
        let to = if fails {
            let mut before = attached(&tab);
            before["type"] = "loadFailed".into();
            before["url"] = url.into();
            before["code"] = (-102).into();
            before["description"] = "ERR_CONNECTION_REFUSED".into();
            assert!(line.hear(&before.to_string()));
            let failed = json!({ "requestId": "load", "errorText": "net::ERR_CONNECTION_REFUSED" });
            says("Network.loadingFailed", failed);
            "chrome-error://chromewebdata/"
        } else {
            url
        };
        let frame = json!({ "id": "main", "loaderId": "load", "url": to });
        says("Page.frameNavigated", json!({ "frame": frame }));
        let mark = json!({ "frameId": "main", "loaderId": "load", "name": "load" });
        says("Page.lifecycleEvent", mark);
        if !fails {
            says("Page.loadEventFired", json!({}));
        }
        let opened = tokio::time::timeout(PATIENCE, opening).await??;
        if fails {
            let error = format!("{:?}", opened.expect_err("it failed"));
            assert!(error.contains("ERR_CONNECTION_REFUSED"), "{error}");
        } else {
            let opened = opened.map_err(|error| anyhow::anyhow!("{error:?}"))?;
            assert_eq!(opened["url"], url);
            assert_eq!(opened["title"], "In the app");
            assert_eq!(opened["loading"], false);
        }
    }
    Ok(())
}

/// An agent reads what the app put where it was told to, and answers a page's
/// picker only while it acts: else the person at the app does.
#[tokio::test]
async fn files_of_a_page_the_app_draws() -> anyhow::Result<()> {
    let world = World::start("files", None)?;
    let (line, told) = be_the_app(&world.desktop);
    let opening = one_more(&world, "agent");
    let tab = taken(&world, &line, &[], opening).await?;
    let asks = async |operation, input| {
        let ask = Ask {
            timeout_ms: Some(60_000),
            ..Ask::new(operation, input, Some(tab.clone()))
        };
        let scope = Scope {
            environment_id: "environment-1".to_owned(),
            thread_id: "thread-1".to_owned(),
            provider_session_id: "agent".to_owned(),
            provider_instance_id: "codex".to_owned(),
        };
        let answer = tokio::time::timeout(PATIENCE, world.broker.invoke(&scope, ask)).await?;
        let answer = answer.result;
        answer.map_err(|error| anyhow::anyhow!("{error:?}"))
    };
    let pickers = || std::mem::take(&mut told.lock().expect("told").pickers);
    // An opening presses nothing: a picker meanwhile is the person's.
    until("the folder", || {
        !told.lock().expect("told").folder.is_empty()
    })
    .await?;
    world.settle().await;
    assert_eq!(pickers(), [false; 0]);
    asks(Operation::Evaluate, json!({ "expression": "1" })).await?;
    until("the person's turn", || {
        told.lock().expect("told").pickers.len() == 2
    })
    .await?;
    assert_eq!(pickers(), [true, false]);
    asks(Operation::Status, json!({})).await?;
    world.settle().await;
    assert_eq!(pickers(), [false; 0]);

    let folder = std::path::PathBuf::from(&told.lock().expect("told").folder);
    std::fs::write(folder.join("app-1"), "noon,4.2")?;
    for (method, params) in [
        (
            "Browser.downloadWillBegin",
            json!({ "guid": "app-1", "frameId": "page", "url": "http://localhost:5173/tide.csv",
                "suggestedFilename": "../tide.csv" }),
        ),
        (
            "Browser.downloadProgress",
            json!({ "guid": "app-1", "state": "completed" }),
        ),
    ] {
        let mut said = attached(&tab);
        said["type"] = "cdp".into();
        said["message"] = json!({ "method": method, "params": params })
            .to_string()
            .into();
        assert!(line.hear(&said.to_string()));
    }
    let listed = async {
        loop {
            let status = asks(Operation::Status, json!({})).await?;
            if let Some(file) = status["downloads"].get(0) {
                return anyhow::Ok(file.clone());
            }
            world.settle().await;
        }
    };
    let file = tokio::time::timeout(PATIENCE, listed).await??;
    assert_eq!(file["url"], "http://localhost:5173/tide.csv");
    let path = file["path"].as_str().expect("a path");
    assert!(path.ends_with(".csv") && !path.contains("tide"), "{path}");
    assert_eq!(std::fs::read_to_string(path)?, "noon,4.2");
    Ok(())
}

/// Below what the app says of a failure is the page before. An agent neither
/// reads it nor does anything there.
#[tokio::test]
async fn a_page_that_did_not_load_is_none() -> anyhow::Result<()> {
    let world = World::start("no page", None)?;
    let (line, _told) = be_the_app(&world.desktop);
    let opening = one_more(&world, "agent");
    let tab = taken(&world, &line, &[], opening).await?;
    let says = |method: &str, params: Value| {
        let event = json!({ "method": method, "params": params, "sessionId": "session" });
        let mut said = attached(&tab);
        said["type"] = "cdp".into();
        said["message"] = event.to_string().into();
        assert!(line.hear(&said.to_string()));
    };
    let url = "http://localhost:9/";
    let request = json!({
        "requestId": "load", "loaderId": "load", "frameId": "main", "type": "Document",
        "request": { "url": url, "method": "GET" },
    });
    says("Network.requestWillBeSent", request);
    let failed = json!({ "requestId": "load", "errorText": "net::ERR_CONNECTION_REFUSED" });
    says("Network.loadingFailed", failed);
    let frame = json!({ "id": "main", "loaderId": "load", "url": "chrome-error://chromewebdata/" });
    says("Page.frameNavigated", json!({ "frame": frame }));
    world.settle().await;
    let asks = async |operation, input| {
        let ask = Ask {
            timeout_ms: Some(60_000),
            ..Ask::new(operation, input, Some(tab.clone()))
        };
        let scope = Scope {
            environment_id: "environment-1".to_owned(),
            thread_id: "thread-1".to_owned(),
            provider_session_id: "agent".to_owned(),
            provider_instance_id: "codex".to_owned(),
        };
        tokio::time::timeout(PATIENCE, world.broker.invoke(&scope, ask))
            .await
            .map(|answer| answer.result)
    };
    for (operation, input) in [
        (Operation::Evaluate, json!({ "expression": "1" })),
        (Operation::Press, json!({ "key": "a" })),
        (Operation::WaitFor, json!({ "text": "In the app" })),
    ] {
        let refused = asks(operation, input).await?.expect_err("no page");
        let refused = format!("{refused:?}");
        assert!(refused.contains("ERR_CONNECTION_REFUSED"), "{refused}");
    }
    let snapshot = asks(Operation::Snapshot, json!({})).await?;
    let snapshot = snapshot.map_err(|error| anyhow::anyhow!("{error:?}"))?;
    assert_eq!(snapshot["url"], url);
    assert_eq!(snapshot["loadError"]["code"], -102);
    assert_eq!(snapshot["accessibilityTree"], "");
    assert_eq!(snapshot["screenshot"]["width"], 64);
    let status = asks(Operation::Status, json!({})).await?;
    let status = status.map_err(|error| anyhow::anyhow!("{error:?}"))?;
    assert_eq!(status["title"], Value::Null);
    assert_eq!(status["loadError"]["code"], -102);
    Ok(())
}

/// Two wait for the page of one tab, and it cannot be made: both hear so, and
/// no second one is begun behind their backs. The next who asks gets one.
#[tokio::test]
async fn who_waits_for_a_page_that_fails_is_told_the_same() -> anyhow::Result<()> {
    let world = World::start("shared", None)?;
    let (line, mut messages) = world.desktop.connect().expect("the only app");
    let tab = world.open()?;
    world.settle().await;
    let find = || {
        let (server, tab) = (Arc::clone(&world.server), tab.clone());
        tokio::spawn(async move { server.find("thread-1", &tab).await.map(drop) })
    };
    let waiting = [find(), find()];
    assert!(line.hear(&attached(&tab).to_string()));
    let refused = async {
        loop {
            let text = messages.recv().await.expect("the server asks");
            let mut message: Value = serde_json::from_str(&text).expect("JSON");
            let Some(asked) = message["message"].as_str() else {
                continue;
            };
            let asked: Value = serde_json::from_str(asked).expect("JSON");
            assert_eq!(asked["method"], "Target.getTargets");
            let none = json!({ "id": asked["id"], "result": { "targetInfos": [] } });
            message["message"] = none.to_string().into();
            assert!(line.hear(&message.to_string()));
            return;
        }
    };
    tokio::time::timeout(PATIENCE, refused).await?;
    for waiting in waiting {
        let told = tokio::time::timeout(PATIENCE, waiting).await??;
        let told = told.expect_err("no page").to_string();
        assert!(told.contains("has no page"), "{told}");
    }
    world.settle().await;
    while let Ok(text) = messages.try_recv() {
        assert!(!text.contains("getTargets"), "a second try: {text}");
    }

    let again = find();
    let answering = async {
        loop {
            let size = up_to_the_size(&line, &mut messages).await;
            assert!(line.hear(&size.to_string()));
        }
    };
    tokio::select! {
        found = tokio::time::timeout(PATIENCE, again) => found???,
        () = answering => unreachable!(),
    }
    assert!(world.server.existing("thread-1", &tab).is_some());
    Ok(())
}
