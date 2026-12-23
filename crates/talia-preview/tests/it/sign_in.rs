//! HTTP sign-in: who is asked, who may answer, and that nothing keeps what
//! they typed.

use axum::Router;
use axum::http::header::{AUTHORIZATION, WWW_AUTHENTICATE};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse as _};
use axum::routing::get;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use talia_preview::browser::viewer::{Ask, Output, Viewer as Watching};
use talia_preview::tools::broker::Operation;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::agent::World;
use crate::support::{Server, Viewer, installed_browser};

const USER: &str = "somebody";
const PASSWORD: &str = "open-sesame";

/// `/` is open, `/vault` asks who is there, `/framed` holds the vault of
/// another site and `/alerts` says two things.
async fn site() -> anyhow::Result<String> {
    let vault = get(|headers: HeaderMap| async move {
        let wanted = format!("Basic {}", STANDARD.encode(format!("{USER}:{PASSWORD}")));
        let said = headers.get(AUTHORIZATION);
        if said.is_some_and(|said| said.as_bytes() == wanted.as_bytes()) {
            return Html("<!doctype html><title>inside</title>").into_response();
        }
        let asked = (WWW_AUTHENTICATE, "Basic realm=\"the vault\"");
        let outside = Html("<!doctype html><title>outside</title>");
        (StatusCode::UNAUTHORIZED, [asked], outside).into_response()
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let framed = format!(
        "<!doctype html><title>framed</title>\
         <iframe src='http://localhost:{port}/vault'></iframe>"
    );
    let router = Router::new()
        .route(
            "/",
            get(|| async { Html("<!doctype html><title>open</title>") }),
        )
        .route(
            "/alerts",
            get(|| async {
                Html(
                    "<!doctype html><title>alerts</title><script>\
                     onload = () => setTimeout(() => { \
                         alert('one'); alert('two'); document.title = 'both' }, 100)</script>",
                )
            }),
        )
        .route("/framed", get(|| async move { Html(framed) }))
        .route("/vault", vault);
    let address = format!("http://{}", listener.local_addr()?);
    tokio::spawn(async move { axum::serve(listener, router).await });
    Ok(address)
}

/// The next prompt whose id is not `before`.
async fn prompt(viewer: &mut Viewer, before: &[Value]) -> anyhow::Result<Value> {
    let said = viewer
        .until_said(|said| {
            let id = &said["dialog"]["authChallengeId"];
            id.is_string() && !before.contains(id)
        })
        .await?;
    Ok(said["dialog"].clone())
}

fn answer(prompt: &Value, password: &str) -> Value {
    json!({
        "type": "dialog", "accept": true,
        "authChallengeId": prompt["authChallengeId"],
        "username": USER, "password": password,
    })
}

#[tokio::test]
async fn the_person_who_holds_the_tab_signs_in() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    let tab = server.open_tab(&site).await?;
    server
        .until(|tab| tab["navStatus"]["title"] == "open")
        .await?;
    let mut viewer = server.watch(&tab, "operator").await?;
    viewer
        .send(json!({ "type": "navigate", "url": format!("{site}/vault") }))
        .await?;
    let first = prompt(&mut viewer, &[]).await?;
    assert_eq!(
        (&first["type"], &first["message"], &first["defaultValue"]),
        (
            &json!("auth"),
            &json!(format!("{site} asks you to sign in. It says: the vault")),
            &json!("")
        )
    );

    // An answer to another prompt changes nothing.
    let mut stale = answer(&first, PASSWORD);
    stale["authChallengeId"] = "another".into();
    viewer.send(stale).await?;
    // A wrong password is asked for again.
    viewer.send(answer(&first, "guess")).await?;
    let mut seen = vec![first["authChallengeId"].clone()];
    let second = prompt(&mut viewer, &seen).await?;
    seen.push(second["authChallengeId"].clone());
    viewer.send(answer(&second, PASSWORD)).await?;
    let inside = server
        .until(|tab| tab["navStatus"]["title"] == "inside")
        .await?;
    assert!(!inside.to_string().contains(PASSWORD), "{inside}");
    viewer
        .until_said(|said| said["type"] == "control" && said["dialog"].is_null())
        .await?;
    server.stop().await
}

#[tokio::test]
async fn a_prompt_is_turned_down_or_left_behind() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    let vault = format!("{site}/vault");
    let tab = server.open_tab(&vault).await?;
    let mut viewer = server.watch(&tab, "operator").await?;
    let first = prompt(&mut viewer, &[]).await?;

    // Going elsewhere leaves it.
    viewer
        .send(json!({ "type": "navigate", "url": site }))
        .await?;
    server
        .until(|tab| tab["navStatus"]["title"] == "open")
        .await?;
    viewer
        .until_said(|said| said["type"] == "control" && said["dialog"].is_null())
        .await?;

    viewer
        .send(json!({ "type": "navigate", "url": vault }))
        .await?;
    let seen = [first["authChallengeId"].clone()];
    let second = prompt(&mut viewer, &seen).await?;
    let mut no = answer(&second, PASSWORD);
    no["accept"] = false.into();
    viewer.send(no).await?;
    server
        .until(|tab| tab["navStatus"]["title"] == "outside")
        .await?;
    server.stop().await
}

#[tokio::test]
async fn an_agent_sees_the_prompt_and_may_only_turn_it_down() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let site = site().await?;
    let world = World::start(&browser).await?;
    let agents = &world.agents;
    let done = |result: Result<Value, _>| result.map_err(|error| anyhow::anyhow!("{error:?}"));
    let vault = format!("{site}/vault");
    // A new tab whose first page asks comes back with the prompt.
    let opened = agents
        .call("one", Operation::Open, json!({ "url": vault }), None)
        .await;
    done(opened)?;
    let status = done(agents.status().await)?;
    let prompt = &status["dialog"];
    assert_eq!(prompt["type"], "auth", "{status}");

    let dialog = async |input: Value| agents.call("one", Operation::Dialog, input, None).await;
    let id = &prompt["authChallengeId"];
    let accepted = format!(
        "{:?}",
        dialog(json!({ "accept": true, "authChallengeId": id })).await
    );
    assert!(
        accepted.contains("Enter HTTP sign-in credentials in the Browser panel."),
        "{accepted}"
    );
    let unnamed = format!("{:?}", dialog(json!({ "accept": false })).await);
    assert!(
        unnamed.contains("The browser dialog has changed."),
        "{unnamed}"
    );
    let after = done(dialog(json!({ "accept": false, "authChallengeId": id })).await)?;
    assert_eq!(after["dialog"], Value::Null);

    // And a navigation ends with the prompt, without waiting for an answer.
    let navigated = agents
        .call("one", Operation::Navigate, json!({ "url": vault }), None)
        .await;
    done(navigated)?;
    let status = done(agents.status().await)?;
    assert_eq!(status["dialog"]["type"], "auth", "{status}");
    world.server.shutdown().await;
    Ok(())
}

/// Every document's request waits to be let on, which must not wait for the
/// page: one that renames its address over and over and then never answers
/// can be left all the same.
#[tokio::test]
async fn a_page_that_stops_answering_can_still_be_left() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    const BUSY: &str = "<!doctype html><title>busy</title><script>\
        onload = () => setTimeout(() => { \
            for (let n = 0; n < 100; n++) history.pushState(null, '', '?' + n); \
            for (;;); }, 300)</script>";
    let router = Router::new()
        .route("/", get(|| async { Html(BUSY) }))
        .route(
            "/next",
            get(|| async { Html("<!doctype html><title>next</title>") }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    tokio::spawn(async move { axum::serve(listener, router).await });
    let server = Server::start(Some(&browser)).await?;
    let tab = server
        .open_tab(&format!("http://127.0.0.1:{port}/"))
        .await?;
    let mut viewer = server.watch(&tab, "operator").await?;
    viewer.send(json!({ "type": "takeControl" })).await?;
    // The first of the new addresses is read; the rest queue up behind it.
    server
        .until(|tab| {
            tab["navStatus"]["url"]
                .as_str()
                .is_some_and(|url| url.contains('?'))
        })
        .await?;
    viewer
        .send(json!({ "type": "navigate", "url": format!("http://127.0.0.1:{port}/next") }))
        .await?;
    let left = server.until(|tab| tab["navStatus"]["title"] == "next");
    tokio::time::timeout(std::time::Duration::from_secs(10), left).await??;
    server.stop().await
}

/// Adds what a viewer has been sent since the last time.
fn read(output: &mut UnboundedReceiver<Output>, into: &mut String) {
    while let Ok(sent) = output.try_recv() {
        if let Output::Message(message) = sent {
            into.push_str(&message.to_string());
        }
    }
}

#[tokio::test]
async fn only_who_holds_the_tab_answers_and_the_password_is_told_to_nobody() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let site = site().await?;
    let world = World::start(&browser).await?;
    let agents = &world.agents;
    let done = |result: Result<Value, _>| result.map_err(|error| anyhow::anyhow!("{error:?}"));
    let vault = format!("{site}/vault");
    let opened = agents
        .call("one", Operation::Open, json!({ "url": vault }), None)
        .await;
    done(opened)?;
    let status = done(agents.status().await)?;
    let tab_id = status["tabId"].as_str().unwrap_or_default().to_owned();
    let tab = world
        .server
        .existing("thread", &tab_id)
        .ok_or_else(|| anyhow::anyhow!("no tab {status}"))?;
    let ask = |can_operate| Ask {
        max_width: 640,
        max_height: 400,
        quality: 50,
        can_operate,
        paused: true,
    };
    let (person, mut to_person) = Watching::attach(&tab, ask(true)).await?;
    let (reader, mut to_reader) = Watching::attach(&tab, ask(false)).await?;
    let (other, mut to_other) = Watching::attach(&tab, ask(true)).await?;
    let says = async |viewer: &Watching, message: Value| {
        viewer.input(&tab, &agents.sessions, &message).await;
    };
    says(&person.viewer, json!({ "type": "takeControl" })).await;
    let sign_in = answer(&status["dialog"], PASSWORD);
    // Neither a viewer without the tab nor one that only reads answers.
    says(&reader.viewer, json!({ "type": "takeControl" })).await;
    says(&reader.viewer, sign_in.clone()).await;
    says(&other.viewer, sign_in.clone()).await;
    let still = done(agents.status().await)?;
    assert_eq!(still["dialog"], status["dialog"]);
    says(&person.viewer, sign_in).await;
    let mut told = String::new();
    tokio::time::timeout(crate::support::PATIENCE, async {
        loop {
            let status = done(agents.status().await)?;
            read(&mut to_person, &mut told);
            if status["title"] == "inside" {
                told.push_str(&status.to_string());
                return anyhow::Ok(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await??;
    says(&person.viewer, json!({ "type": "releaseControl" })).await;
    let page = done(
        agents
            .call("one", Operation::Snapshot, json!({}), None)
            .await,
    )?;
    assert!(page.to_string().contains("/vault"), "{page}");
    told.push_str(&page.to_string());
    for output in [&mut to_person, &mut to_reader, &mut to_other] {
        read(output, &mut told);
    }
    let header = STANDARD.encode(format!("{USER}:{PASSWORD}"));
    assert!(told.contains("authChallengeId"), "{told}");
    assert!(
        !told.contains(PASSWORD) && !told.contains(&header),
        "{told}"
    );
    world.server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_frame_of_another_site_that_asks_is_named() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    let tab = server.open_tab(&format!("{site}/framed")).await?;
    let mut viewer = server.watch(&tab, "operator").await?;
    let asked = prompt(&mut viewer, &[]).await?;
    let other = site.replace("127.0.0.1", "localhost");
    assert_eq!(
        asked["message"],
        json!(format!("{other} asks you to sign in. It says: the vault"))
    );
    server.stop().await
}

#[tokio::test]
async fn the_second_of_two_alerts_stays_to_be_answered() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    let tab = server.open_tab(&format!("{site}/alerts")).await?;
    let mut viewer = server.watch(&tab, "operator").await?;
    for word in ["one", "two"] {
        viewer
            .until_said(|said| said["dialog"]["message"] == word)
            .await?;
        viewer
            .send(json!({ "type": "dialog", "accept": true }))
            .await?;
    }
    server
        .until(|tab| tab["navStatus"]["title"] == "both")
        .await?;
    server.stop().await
}
