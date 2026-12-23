//! `t3_mcp_servers_read` and `t3_mcp_server_update` against what upstream
//! answered (`upstream/TaliaMcpServerTools.test.ts`), and what becomes of a
//! sign-in when an agent saves a server.

use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use axum::Router;
use axum::extract::State;
use axum::http::{Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use futures_util::stream::BoxStream;
use serde_json::{Value, json};
use talia_app::{Feature, Need, Phase, Registry};
use talia_contracts::OrchestrationProjectShell;
use talia_kernel::{Cause, SettingsReader};
use talia_mcp::McpSignInFeature;
use talia_model::ThreadId;
use talia_shell::{ProjectChange, ProjectShells};
use talia_store::Store;
use tempfile::TempDir;
use tokio::net::{TcpListener, TcpStream};

use crate::support::World;
use crate::threads::{Stage, signing_stage, stage};
use crate::tools::filled;

/// The thread of the fixture that works with full access, and its project.
const THREAD: &str = "t-running";
const PROJECT: &str = "project:one";

struct Projects;

#[async_trait]
impl ProjectShells for Projects {
    async fn list(&self) -> Result<Vec<OrchestrationProjectShell>, Cause> {
        let project = json!({
            "id": PROJECT, "title": "One", "workspaceRoot": "/nowhere",
            "defaultModelSelection": null, "scripts": [],
            "createdAt": "2026-01-01T00:00:00.000Z", "updatedAt": "2026-01-01T00:00:00.000Z",
        });
        Ok(vec![
            serde_json::from_value(project).map_err(talia_kernel::cause)?,
        ])
    }

    fn changes(&self, _after: i64) -> BoxStream<'static, Result<ProjectChange, Cause>> {
        Box::pin(futures_util::stream::pending())
    }
}

/// The refs the recorder's `request_secret` had given out, stored as this
/// server stores them.
const KEPT: [(&str, char, &str); 4] = [
    ("secret-ref:token", 'a', "made-up-token"),
    ("secret-ref:client", 'b', "made-up-client-secret"),
    ("secret-ref:env", 'c', "made-up-env-value"),
    ("secret-ref:project", 'd', "made-up-project-value"),
];

fn kept_as(digit: char) -> String {
    std::iter::repeat_n(digit, 32).collect()
}

fn keep_secrets(state: &Path) {
    let files = talia_settings::SecretFiles::new(state);
    for (_, digit, value) in KEPT {
        let entry = json!({ "projectId": PROJECT, "value": value, "savedAt": 0 });
        let name = format!("secret-request-{}", kept_as(digit));
        files.set(&name, entry.to_string().as_bytes()).unwrap();
    }
}

struct Around {
    store: Arc<Store>,
    reader: OnceLock<Need<dyn SettingsReader>>,
}

impl Feature for Around {
    fn name(&self) -> &'static str {
        "around"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<Store>(Arc::clone(&self.store));
        app.provides::<dyn ProjectShells>(Arc::new(Projects));
        let _ = self.reader.set(app.needs::<dyn SettingsReader>());
    }
}

async fn around(directory: &TempDir) -> Around {
    std::fs::write(directory.path().join("environment-id"), "here\n").unwrap();
    Around {
        store: Arc::new(filled(directory).await),
        reader: OnceLock::new(),
    }
}

/// The JSON the agent reads and whether the tool failed; `None` for arguments
/// the endpoint turned down.
async fn call(world: &World, tool: &str, arguments: Value) -> Option<(Value, bool)> {
    let (session, _lease) = world.sign_in(THREAD).await;
    let params = json!({ "name": tool, "arguments": arguments });
    let answer = world.ask(&session, "tools/call", params).await;
    if answer.get("error").is_some() {
        return None;
    }
    let result = &answer["result"];
    let text = result["content"][0]["text"].as_str().expect("text");
    let failed = result["isError"] == true;
    let read = serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_owned()));
    Some((read, failed))
}

/// Upstream's recorder has its own names for the project and the refs.
fn here(value: &Value) -> Value {
    let mut text = talia_json::stringify(value).replace("project:talia", PROJECT);
    for (recorded, digit, _) in KEPT {
        text = text.replace(recorded, &format!("secret-ref:{}", kept_as(digit)));
    }
    serde_json::from_str(&text).unwrap()
}

#[tokio::test]
async fn servers_are_read_and_saved_as_upstream_does() {
    let directory = tempfile::tempdir().unwrap();
    let around = around(&directory).await;
    keep_secrets(directory.path());
    let world = World::with_settings(directory.path(), &[&around, &talia_settings::Settings]);
    world.start(Phase::Configure).await;
    let settings = || {
        let reader = around.reader.get().unwrap().get();
        serde_json::to_value(&*reader.current()).unwrap()
    };
    let recorded = crate::support::fixture("wire/mcp-server-tools.json");
    for record in recorded.as_array().unwrap() {
        let says = record["says"].as_str().unwrap();
        let tool = record["tool"].as_str().unwrap();
        let answer = call(&world, tool, here(&record["arguments"])).await;
        let expected = &record["answer"];
        let turned_down = expected["result"]["_tag"] == "AiError";
        match answer {
            None => assert!(turned_down, "{says}: turned down"),
            Some((read, failed)) => {
                assert!(!turned_down, "{says}: {read}");
                assert_eq!(failed, expected["isFailure"] == true, "{says}: {read}");
                assert_eq!(
                    talia_json::stringify(&read),
                    talia_json::stringify(&expected["result"]),
                    "{says}"
                );
            }
        }
        let held = settings();
        assert_eq!(held["mcpServers"], record["servers"], "{says}");
        let own = &held["projectSettingsOverrides"][PROJECT]["mcpServers"];
        assert_eq!(*own, record["projects"], "{says}");
    }
    world.stop().await;
}

/// An MCP server that wants OAuth, at any path.
async fn answer(State(base): State<Arc<Mutex<String>>>, method: Method, uri: Uri) -> Response {
    let base = base.lock().unwrap().clone();
    let json = |status: StatusCode, value: Value| {
        let kind = [(header::CONTENT_TYPE, "application/json")];
        (status, kind, value.to_string()).into_response()
    };
    match (method, uri.path()) {
        (Method::GET, "/.well-known/oauth-authorization-server") => json(
            StatusCode::OK,
            json!({
                "issuer": base,
                "authorization_endpoint": format!("{base}/authorize"),
                "token_endpoint": format!("{base}/token"),
                "registration_endpoint": format!("{base}/register"),
            }),
        ),
        (Method::POST, "/register") => json(StatusCode::CREATED, json!({ "client_id": "c" })),
        (Method::POST, "/token") => json(
            StatusCode::OK,
            json!({ "access_token": "t", "expires_in": 3600, "refresh_token": "r" }),
        ),
        _ => json(StatusCode::NOT_FOUND, json!({})),
    }
}

async fn serve_provider(listener: TcpListener, known_as: String) {
    let base = Arc::new(Mutex::new(known_as));
    let app = Router::new().fallback(answer).with_state(base);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
}

async fn listen() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    (listener, address)
}

async fn provider() -> String {
    let (listener, address) = listen().await;
    serve_provider(listener, address.clone()).await;
    address
}

/// The provider behind a door that hangs up on every caller while it is shut.
async fn behind_a_door() -> (String, Arc<AtomicBool>) {
    let (door, address) = listen().await;
    let (inside, _) = listen().await;
    let behind = inside.local_addr().unwrap();
    serve_provider(inside, address.clone()).await;
    let shut = Arc::new(AtomicBool::new(true));
    let is_shut = Arc::clone(&shut);
    tokio::spawn(async move {
        loop {
            let (mut caller, _) = door.accept().await.unwrap();
            if is_shut.load(Ordering::SeqCst) {
                continue;
            }
            tokio::spawn(async move {
                let mut inside = TcpStream::connect(behind).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut caller, &mut inside).await;
            });
        }
    });
    (address, shut)
}

fn server(url: &str) -> Value {
    json!({ "enabled": true, "transport": { "type": "http", "url": url } })
}

/// Signs in to the environment's server "logs", as Settings does.
async fn sign_in(world: &World) {
    let started = world.rpc("mcpGateway.signIn.start", json!({ "server": "logs" }));
    let started = started.await.unwrap();
    let asked = url::Url::parse(started["authorizationUrl"].as_str().unwrap()).unwrap();
    let param = |wanted: &str| {
        let found = asked.query_pairs().find(|(name, _)| name == wanted);
        found.unwrap().1.into_owned()
    };
    let callback = format!(
        "{}?code=the-code&state={}",
        param("redirect_uri"),
        param("state")
    );
    let finish = json!({ "server": "logs", "callbackUrl": callback });
    world
        .rpc("mcpGateway.signIn.complete", finish)
        .await
        .unwrap();
}

/// How many sign-ins are stored.
fn grants(state: &Path) -> usize {
    let Ok(files) = std::fs::read_dir(state.join("secrets")) else {
        return 0;
    };
    files
        .filter_map(Result::ok)
        .filter(|file| {
            let name = file.file_name();
            name.to_string_lossy().starts_with("mcp-client-oauth-")
        })
        .count()
}

#[tokio::test]
async fn a_sign_in_does_not_outlive_the_address_an_agent_moves_a_server_from() {
    let base = provider().await;
    let (first, second) = (format!("{base}/mcp"), format!("{base}/other"));
    let directory = tempfile::tempdir().unwrap();
    let around = around(&directory).await;
    let signing = McpSignInFeature::default();
    let services: [&dyn Feature; 3] = [&around, &signing, &talia_settings::Settings];
    let world = World::with_settings(directory.path(), &services);
    world.start(Phase::Configure).await;
    // As Settings changes them, without the sign-outs it does itself.
    let settings = async |patch: Value| {
        let changed = world.rpc("server.updateSettings", json!({ "patch": patch }));
        changed.await.unwrap();
    };
    let update = async |server: Value| {
        let arguments = json!({ "name": "logs", "server": server });
        let (read, failed) = call(&world, "t3_mcp_server_update", arguments)
            .await
            .unwrap();
        assert!(!failed, "{read}");
    };

    let logs = json!({ "logs": server(&first) });
    settings(json!({ "mcpGatewayEnabled": true, "mcpServers": logs })).await;
    sign_in(&world).await;
    assert_eq!(grants(directory.path()), 1);
    // The same address again keeps it, a new one and a removal do not.
    update(json!({ "url": first })).await;
    assert_eq!(grants(directory.path()), 1);
    update(json!({ "url": second })).await;
    assert_eq!(grants(directory.path()), 0);
    settings(json!({ "mcpServers": logs })).await;
    sign_in(&world).await;
    update(Value::Null).await;
    assert_eq!(grants(directory.path()), 0);

    // A project's own server at the address goes on using it.
    let own = json!({ PROJECT: { "mcpServers": logs } });
    settings(json!({ "mcpServers": logs, "projectSettingsOverrides": own })).await;
    sign_in(&world).await;
    update(json!({ "url": second })).await;
    assert_eq!(grants(directory.path()), 1);

    // One left over at an address is not the new server's.
    settings(json!({
        "mcpServers": { "logs": null },
        "projectSettingsOverrides": { PROJECT: null },
    }))
    .await;
    assert_eq!(grants(directory.path()), 1);
    update(json!({ "url": first })).await;
    assert_eq!(grants(directory.path()), 0);
    world.stop().await;
}

const UPDATE: &str = "t3_mcp_server_update";

#[tokio::test]
async fn a_server_that_was_down_when_saved_is_asked_about_its_sign_in_again() {
    let (base, shut) = behind_a_door().await;
    let url = format!("{base}/mcp");
    let on = json!({ "mcpGatewayEnabled": true });
    let stage = signing_stage("wire/thread-tools.json", on).await;
    // A card goes on the run of an agent's session.
    let thread = "providerThreadId";
    changed(&stage, "run.created", "run.updated", thread, "pt-running").await;
    let save = async || {
        let arguments = json!({ "name": "logs", "server": { "url": url } });
        let (read, failed) = call(&stage.world, UPDATE, arguments).await.unwrap();
        assert!(!failed, "{read}");
    };
    save().await;
    assert_eq!(stage.sign_in_cards(THREAD).await, Vec::<Value>::new());
    // It is up now, and the thread's agent is told that it wants a sign-in.
    shut.store(false, Ordering::SeqCst);
    save().await;
    let cards = stage.sign_in_cards(THREAD).await;
    assert_eq!(cards.len(), 1, "{cards:?}");
    assert_eq!(cards[0]["title"], "Sign in to logs");
    assert_eq!(
        cards[0]["mcpSignIn"],
        json!({ "server": "logs", "requested": true })
    );
    // As upstream writes it, past the commands: told once more in the same run,
    // the one card is written again.
    save().await;
    assert_eq!(stage.sign_in_cards(THREAD).await.len(), 1);
    assert_eq!(stage.sign_in_writes(THREAD).await, (2, 0, 0));
    stage.world.stop().await;
}

/// A change of the seeded thread: what it recorded as `seeded`, recorded again
/// as `now` with one field other.
async fn changed(stage: &Stage, seeded: &str, now: &str, field: &str, value: &str) {
    let seed = stage.recorded["seed"].as_array().unwrap();
    let first = seed
        .iter()
        .find(|event| event["type"] == seeded && event["threadId"] == THREAD);
    let mut event = first.unwrap().clone();
    event["id"] = json!("event:a-change");
    event["type"] = json!(now);
    event["payload"][field] = json!(value);
    stage.record(event).await;
}

/// Lets a call get as far as it can while something holds it: each round goes
/// through the store once, as the call's own reads do. A call that nothing
/// holds is through in about a hundred.
async fn as_far_as_it_gets<F: Future>(stage: &Stage, mut call: Pin<&mut F>) {
    for _ in 0..1000 {
        assert!(
            futures_util::poll!(&mut call).is_pending(),
            "it did not wait"
        );
        stage.sign_in_cards(THREAD).await;
    }
}

#[tokio::test]
async fn a_second_save_of_a_thread_sees_what_the_first_saved() {
    let logs = json!({ "enabled": true, "transport": {
        "type": "http", "url": "https://logs.invalid/mcp",
        "headers": [{ "name": "Authorization", "value": "made-up", "sensitive": true }],
    }});
    let stage = stage(
        "wire/thread-tools.json",
        json!({ "mcpServers": { "logs": logs } }),
    )
    .await;
    let gate = stage.world.hold_next_change();
    let remove = json!({ "name": "logs", "server": null });
    let remove = call(&stage.world, UPDATE, remove);
    let save = async {
        // The removal is checked and about to be written.
        gate.reached.notified().await;
        let headers = json!({ "Authorization": { "stored": true } });
        let server = json!({ "url": "https://elsewhere.invalid/mcp", "headers": headers });
        let arguments = json!({ "name": "logs", "server": server });
        let mut save = std::pin::pin!(call(&stage.world, UPDATE, arguments));
        as_far_as_it_gets(&stage, save.as_mut()).await;
        gate.open.notify_one();
        save.await.unwrap()
    };
    let (removed, (saved, failed)) = tokio::join!(remove, save);
    assert!(!removed.unwrap().1);
    assert!(failed, "{saved}");
    assert!(
        saved
            .to_string()
            .contains("No secret is stored for Authorization."),
        "{saved}"
    );
    stage.world.stop().await;
}

#[tokio::test]
async fn a_mode_lowered_while_a_save_waits_for_the_thread_ends_it() {
    let stage = stage("wire/thread-tools.json", json!({})).await;
    let thread: ThreadId = serde_json::from_value(json!(THREAD)).unwrap();
    let held = stage.dispatcher().lock_thread(&thread).await;
    let arguments = json!({ "name": "logs", "server": { "url": "https://logs.invalid/mcp" } });
    let mut save = std::pin::pin!(call(&stage.world, UPDATE, arguments));
    // Past the check at the door, and waiting for the thread.
    as_far_as_it_gets(&stage, save.as_mut()).await;
    let kind = "thread.runtime-mode-updated";
    let (field, mode) = ("runtimeMode", "approval-required");
    changed(&stage, "thread.created", kind, field, mode).await;
    drop(held);
    let (answer, failed) = save.await.unwrap();
    assert!(failed, "{answer}");
    assert!(answer.to_string().contains("full-access"), "{answer}");
    let (read, _) = call(&stage.world, "t3_mcp_servers_read", json!({}))
        .await
        .unwrap();
    assert_eq!(read, json!({ "servers": {} }));
    stage.world.stop().await;
}
