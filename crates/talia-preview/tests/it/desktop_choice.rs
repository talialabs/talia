//! Which tabs the app draws and what is said of the others, against
//! upstream's `ServerBrowser` (`tests/upstream/desktop_choice.record.ts`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use talia_preview::browser::{Config, ServerBrowser};
use talia_preview::desktop::{Desktop, Line};
use talia_preview::model::{EventBody, Runtime};
use talia_preview::sessions::{Open, Sessions};
use talia_preview::tools::broker::{Ask, Broker, Host, Operation, Scope};
use talia_prims::{ManualClock, SeededRandom, Uuids};

use crate::support::{Offline, PATIENCE, app_page, environment, install, installed_browser};

/// The app: it answers for its pages and keeps what else it was told.
#[derive(Default)]
struct Told {
    pages: usize,
    released: Vec<String>,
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
                    let (method, answer) = app_page(asked).expect("an answer");
                    if method == "Target.getTargets" {
                        telling.lock().expect("told").pages += 1;
                    }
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

async fn compare(scenario: &Value) -> anyhow::Result<()> {
    let name = scenario["name"].as_str().unwrap_or_default();
    let home = tempfile::tempdir()?;
    // Without one the tabs the app did not take have no page to ask about.
    let browser = installed_browser();
    if let Some(browser) = &browser {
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
    let app = (scenario["app"] == true).then(|| be_the_app(&desktop));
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
                let opened = sessions.open(Open {
                    thread_id: "thread-1".to_owned(),
                    runtime: Some(Runtime::Server),
                    ..Open::default()
                })?;
                tabs.push(opened.tab_id);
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
                let (operation, input) = if step["do"] == "status" {
                    (Operation::Status, json!({}))
                } else {
                    (Operation::Open, json!({ "show": false }))
                };
                let ask = Ask {
                    timeout_ms: Some(60_000),
                    ..Ask::new(operation, input, Some(tab(&tabs)))
                };
                let scope = Scope {
                    environment_id: "environment-1".to_owned(),
                    thread_id: "thread-1".to_owned(),
                    provider_session_id: "agent".to_owned(),
                    provider_instance_id: "codex".to_owned(),
                };
                let broker = Arc::clone(&broker);
                let asking = async move { broker.invoke(&scope, ask).await.result };
                asked.push((index, tokio::spawn(asking)));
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
        let told = app.as_ref().map(|(_, told)| {
            let mut told = told.lock().expect("told");
            (
                std::mem::take(&mut told.pages),
                std::mem::take(&mut told.released),
            )
        });
        let (pages, released) = told.unwrap_or_default();
        let wanted = expected["pages"].as_array().into_iter().flatten();
        let (ours, own_pages): (Vec<_>, Vec<_>) = wanted.partition(|page| **page == "app");
        assert_eq!(pages, ours.len(), "{name}, step {index}");
        if !own_pages.is_empty() {
            own = true;
            // The browser takes a while of its own to make the page.
            let made = async {
                while browser.is_some() && server.existing("thread-1", &tab(&tabs)).is_none() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            };
            tokio::time::timeout(PATIENCE, made).await?;
        }
        let released: Vec<_> = released
            .iter()
            .map(|released| tabs.iter().position(|tab| tab == released))
            .collect();
        assert_eq!(
            json!(released),
            expected["released"],
            "{name}, step {index}"
        );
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
