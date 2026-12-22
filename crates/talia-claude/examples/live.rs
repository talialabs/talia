//! One turn with the installed `claude` through the driver, as the server runs
//! it. It talks to the real API with this machine's login and costs a little.
//!
//! ```sh
//! cargo run -p talia-claude --example live -- <empty folder> [prompt]
//! ```
//!
//! The model is `claude-haiku-5-5`, or `TALIA_LIVE_MODEL`.

use std::path::PathBuf;
use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_claude::settings::Places;
use talia_claude::{ClaudeFactory, Host};
use talia_kernel::DriverFactory;
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_provider::*;

type Failure = Box<dyn std::error::Error + Send + Sync>;

fn read<T: DeserializeOwned>(value: Value) -> Result<T, Failure> {
    Ok(serde_json::from_value(value)?)
}

#[tokio::main]
async fn main() -> Result<(), Failure> {
    let mut args = std::env::args().skip(1);
    let folder = PathBuf::from(args.next().ok_or("name an empty folder")?).canonicalize()?;
    let prompt = args.next();
    let prompt = prompt
        .as_deref()
        .unwrap_or("Say hello in one short sentence.");
    let model = std::env::var("TALIA_LIVE_MODEL");
    let model = model.unwrap_or_else(|_| "claude-haiku-5-5".to_owned());
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("HOME is not set")?);

    let clock = Arc::new(SystemClock::new());
    let env = talia_kernel::Env {
        clock: clock.clone(),
        uuids: Arc::new(Uuids::new(Arc::new(SystemRandom), clock)),
    };
    let places = Places {
        home,
        managed: "/etc/claude-code".into(),
    };
    let host = Host::new(
        env,
        Arc::new(SystemRandom),
        places,
        folder.join("attachments"),
        Arc::default(),
    );
    let adapter = ClaudeFactory::new(host).adapter(&read(json!("claudeAgent"))?, &json!({}))?;
    let selection: talia_model::ModelSelection =
        read(json!({"instanceId": "claudeAgent", "model": model}))?;
    let policy = RuntimePolicy {
        runtime_mode: read(json!("full-access"))?,
        interaction_mode: read(json!("default"))?,
        cwd: Some(folder.display().to_string()),
        approval_policy: None,
        sandbox_policy: None,
        max_runtime_mode: None,
        workspace: None,
        environment: Default::default(),
    };
    let session = adapter.open_session(OpenSession {
        thread_id: read(json!("live-thread"))?,
        provider_session_id: read(json!("live-session"))?,
        model_selection: selection.clone(),
        runtime_policy: policy.clone(),
        allow_prompt_suggestions: false,
        background_compaction: false,
        resume_from: None,
        initial_native_thread_id: None,
        item_identity_v2: false,
    });
    let OpenAdapterSession {
        runtime,
        mut events,
    } = session.await?;
    let thread = runtime
        .ensure_thread(EnsureThread {
            thread_id: read(json!("live-thread"))?,
            title: Some("Live check".to_owned()),
            model_selection: selection.clone(),
            runtime_policy: policy.clone(),
            provider_session_id: None,
            existing: None,
            force_new: false,
        })
        .await?;
    let turn = StartTurn {
        app_thread: read(json!({
            "id": "live-thread", "createdBy": "user", "creationSource": "web",
            "projectId": "live-project", "title": "Live check",
            "providerInstanceId": "claudeAgent", "modelSelection": selection,
            "runtimeMode": "full-access", "interactionMode": "default",
            "branch": null, "worktreePath": null, "activeProviderThreadId": thread.id,
            "lineage": {
                "parentThreadId": null, "relationshipToParent": null,
                "rootThreadId": "live-thread",
            },
            "forkedFrom": null, "createdAt": thread.created_at,
            "updatedAt": thread.created_at, "archivedAt": null, "settledOverride": null,
            "settledAt": null, "lastVisitedAt": null, "deletedAt": null,
        }))?,
        thread_id: read(json!("live-thread"))?,
        run_id: read(json!("live-run"))?,
        run_ordinal: 1,
        native_thread_has_turns: None,
        provider_turn_ordinal: 1,
        restart_continuation_of: None,
        resume: false,
        attempt_id: read(json!("live-attempt"))?,
        root_node_id: read(json!("live-node"))?,
        provider_thread: thread,
        message: TurnMessage {
            message_id: read(json!("live-message"))?,
            text: prompt.to_owned(),
            attachments: Vec::new(),
            created_by: "user".into(),
            creation_source: "web".into(),
            scheduled_task_id: None,
            sender_thread_id: None,
            carried_steers: Vec::new(),
        },
        inline_context_length: None,
        model_selection: selection,
        runtime_policy: policy,
        app_context: Vec::new(),
        agent_feedback: None,
    };
    runtime.start_turn(turn).await?;
    while let Some(event) = events.recv().await {
        match event? {
            AdapterEvent::MessageUpdated(message) => println!("message: {:?}", message.text),
            AdapterEvent::TurnItemUpdated { item, .. } => {
                let item = serde_json::to_value(item)?;
                println!("item: {} {}", item["type"], item["status"]);
            }
            AdapterEvent::TurnTerminal { status, .. } => {
                println!("end: {status:?}");
                break;
            }
            AdapterEvent::TurnUpdated { turn, .. } => {
                println!("turn: {}", serde_json::to_value(turn)?["status"]);
            }
            AdapterEvent::SessionUpdated(session) => {
                println!("session: {:?}", session.startup_phase);
            }
            _ => {}
        }
    }
    runtime.close().await;
    Ok(())
}
