//! The adapter with Antigravity's flavor against a scripted `agy`.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};
use talia_acp::testing::{Agent, Reply, Session, open_input, soon, usual};
use talia_antigravity::catalog::Catalog;
use talia_antigravity::flavor::Antigravity;
use talia_antigravity::launch::Instance;
use talia_provider::{OpenSession, StartTurn, TerminalStatus};

/// An executable file that is named as `agy` is.
pub fn program(folder: &Path, script: &str) -> String {
    let path = folder.join("agy");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.display().to_string()
}

/// Antigravity with a profile and a home of its own in `folder`.
fn flavor(folder: &Path) -> Antigravity {
    let entry = json!({
        "environment": [{"name": "HOME", "value": folder}],
        "config": {"binaryPath": program(folder, "#!/bin/sh\n")},
    });
    let instance = Instance::read("antigravity", &entry, &Default::default(), folder, folder);
    Antigravity {
        instance: Arc::new(instance.unwrap()),
        catalog: Arc::new(Catalog::open(folder.join("catalog.json"), "oauth-personal")),
        attachments_dir: folder.to_owned(),
        random: Arc::new(talia_prims::SystemRandom),
    }
}

/// An agent whose sessions offer two models.
fn agy() -> impl Fn(&str, &Value) -> Reply + Send + Sync {
    let usual = usual();
    let models = json!([{
        "id": "model", "category": "model", "type": "select", "name": "Model",
        "currentValue": "m-1",
        "options": [{"value": "m-1", "name": "M1"}, {"value": "m-2", "name": "M2"}],
    }]);
    move |method, params| match usual(method, params) {
        Reply::Result(mut result) if matches!(method, "session/new" | "session/resume") => {
            result["configOptions"] = models.clone();
            Reply::Result(result)
        }
        other => other,
    }
}

fn opening(native: Option<&str>) -> OpenSession {
    let mut input = open_input("full-access", native);
    input.model_selection.model = "antigravity-default".parse().unwrap();
    input
}

fn turn(session: &mut Session, text: &str, model: &str) -> StartTurn {
    let mut turn = session.next_turn(text);
    turn.model_selection.model = model.parse().unwrap();
    turn
}

async fn answered(agent: &Agent, session: &mut Session, prompt: &talia_acp::testing::Heard) {
    agent.reply(prompt, json!({"stopReason": "end_turn"}));
    let status = session.terminal().await;
    assert!(
        matches!(status, TerminalStatus::Completed { .. }),
        "{status:?}"
    );
}

#[tokio::test]
async fn a_stop_while_the_session_is_reopened_leaves_the_thread_usable() {
    let folder = tempfile::tempdir().unwrap();
    let agy = agy();
    let resumes = AtomicUsize::new(0);
    let agent = Agent::new(move |method, params| match method {
        "session/resume" if resumes.fetch_add(1, Ordering::SeqCst) == 0 => Reply::Later,
        _ => agy(method, params),
    });
    let mut session = Session::open(&agent, flavor(folder.path()), opening(None))
        .await
        .unwrap();
    // A turn that is stopped: the next one starts `agy` anew.
    let first = turn(&mut session, "go", "antigravity-default");
    let prompt = session.start(first).await;
    let stop = session.stop();
    agent.heard("session/cancel").await;
    agent.reply(&prompt, json!({"stopReason": "cancelled"}));
    soon("the Stop", stop).await.unwrap().unwrap();
    session.terminal().await;
    // Stop while the thread's session is being reopened: the start is given up.
    let again = turn(&mut session, "again", "antigravity-default");
    let runtime = Arc::clone(&session.runtime);
    let start = tokio::spawn(async move { runtime.start_turn(again).await });
    agent.heard("session/resume").await;
    start.abort();
    assert!(start.await.is_err());

    for text in ["one", "two", "three"] {
        let next = turn(&mut session, text, "m-2");
        let prompt = session.start(next).await;
        assert_eq!(prompt.params()["sessionId"], "native-1");
        answered(&agent, &mut session, &prompt).await;
    }
    assert_eq!(agent.count("session/resume"), 2);
}

/// The session is reopened but cannot be set up as asked: the next turn must
/// not take it for set up.
#[tokio::test]
async fn a_session_that_could_not_be_set_up_is_reopened_again() {
    let folder = tempfile::tempdir().unwrap();
    let agent = Agent::new(agy());
    let mut session = Session::open(&agent, flavor(folder.path()), opening(None))
        .await
        .unwrap();
    let first = turn(&mut session, "go", "antigravity-default");
    let prompt = session.start(first).await;
    let stop = session.stop();
    agent.heard("session/cancel").await;
    agent.reply(&prompt, json!({"stopReason": "cancelled"}));
    soon("the Stop", stop).await.unwrap().unwrap();
    session.terminal().await;
    let unknown = turn(&mut session, "again", "not-offered");
    let refused = soon("the refusal", session.runtime.start_turn(unknown)).await;
    assert!(refused.is_err());
    let next = turn(&mut session, "once more", "m-2");
    let prompt = session.start(next).await;
    assert_eq!(agent.count("session/resume"), 2);
    answered(&agent, &mut session, &prompt).await;
}

#[tokio::test]
async fn work_agy_takes_up_by_itself_is_cancelled_before_it_is_continued() {
    let folder = tempfile::tempdir().unwrap();
    let agent = Agent::new(agy());
    let input = opening(Some("old"));
    let mut session = Session::open(&agent, flavor(folder.path()), input)
        .await
        .unwrap();
    let mut continued = turn(&mut session, "carry on", "antigravity-default");
    continued.restart_continuation_of = Some("run-0".to_owned().try_into().unwrap());
    let prompt = session.start(continued).await;
    let mut methods = agent.methods();
    assert_eq!(methods.pop().as_deref(), Some("session/prompt"));
    assert_eq!(methods.pop().as_deref(), Some("session/cancel"));
    answered(&agent, &mut session, &prompt).await;
}
