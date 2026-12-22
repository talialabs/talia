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
use talia_preview::tools::broker::Operation;

use crate::agent::World;
use crate::support::{Server, Viewer, installed_browser};

const USER: &str = "somebody";
const PASSWORD: &str = "open-sesame";

/// `/` is open and `/vault` asks who is there.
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
    let router = Router::new()
        .route(
            "/",
            get(|| async { Html("<!doctype html><title>open</title>") }),
        )
        .route("/vault", vault);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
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
