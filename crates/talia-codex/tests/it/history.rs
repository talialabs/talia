//! What Codex is told to forget, and that it is never told so of a conversation
//! another server goes on with.

use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_kernel::ImportedWork;
use talia_model::{ProviderThread, ThreadId};
use talia_provider::{ForkThread, RollbackTarget, RollbackThread, SessionRuntime};

use crate::codex::{
    Codex, ensure, factory_beside, from, native, policy, resume, selection, session,
};

pub struct Beside;

impl ImportedWork for Beside {
    fn has_thread(&self, _: &ThreadId) -> bool {
        false
    }
    fn has_native_session(&self, native_id: &str) -> bool {
        native_id == "native"
    }
    fn has_folder(&self, _: &Path) -> bool {
        false
    }
}

async fn started(beside: bool) -> (Arc<dyn SessionRuntime>, Codex, ProviderThread) {
    let imported = beside.then(|| Arc::new(Beside) as Arc<dyn ImportedWork>);
    let (factory, mut codex) = factory_beside(Path::new("/nowhere"), 1, imported);
    let mut codex = codex.remove(0);
    let runtime = session(&factory, "codex", &json!({}), &mut codex).await;
    let (thread, ()) = tokio::join!(
        runtime.ensure_thread(ensure()),
        codex.answers("thread/start", native()),
    );
    (runtime, codex, thread.unwrap())
}

fn turn(thread: &ProviderThread, ordinal: u32, native: Option<&str>, status: &str) -> Value {
    let native =
        native.map(|id| json!({ "driver": "codex", "nativeId": id, "strength": "strong" }));
    json!({
        "id": format!("turn-{ordinal}"),
        "providerThreadId": thread.id,
        "nodeId": "node",
        "runAttemptId": null,
        "nativeTurnRef": native,
        "ordinal": ordinal,
        "status": status,
        "startedAt": null,
        "completedAt": null,
    })
}

/// Three turns, of which Codex never saw the second.
fn turns(thread: &ProviderThread) -> Vec<Value> {
    vec![
        turn(thread, 1, Some("one"), "completed"),
        turn(thread, 2, None, "completed"),
        turn(thread, 3, Some("three"), "interrupted"),
        turn(thread, 4, Some("four"), "failed"),
    ]
}

fn to_turn(thread: &ProviderThread, ordinal: usize) -> RollbackThread {
    let turns = turns(thread);
    RollbackThread {
        provider_thread: thread.clone(),
        target: RollbackTarget::Turn {
            checkpoint: from(json!("checkpoint")),
            run_ordinal: 1,
            turn: Box::new(from(turns[ordinal - 1].clone())),
            message: None,
        },
        turns: turns.into_iter().map(from).collect(),
    }
}

fn to_start(thread: &ProviderThread) -> RollbackThread {
    RollbackThread {
        target: RollbackTarget::ThreadStart {
            checkpoint: from(json!("checkpoint")),
        },
        ..to_turn(thread, 1)
    }
}

fn is(status: &str, mode: &str) -> Value {
    let status = json!({ "type": status });
    json!({ "thread": { "id": "native", "historyMode": mode, "status": status, "cwd": "/saved" } })
}

fn page(turns: &[&str], next: Option<&str>) -> Value {
    let turns: Vec<_> = turns.iter().map(|id| json!({ "id": id })).collect();
    json!({ "data": turns, "nextCursor": next })
}

fn as_of(id: &str) -> Value {
    json!({ "thread": { "id": id, "createdAt": 1, "updatedAt": 7 }, "model": "gpt" })
}

#[tokio::test]
async fn codex_forgets_what_is_newer_than_the_turn_that_stays() {
    let (runtime, mut codex, thread) = started(false).await;
    let (undone, ()) = tokio::join!(runtime.rollback_thread(to_turn(&thread, 1)), async {
        codex.takes("thread/read", is("idle", "paginated")).await;
        let asked = codex
            .takes("thread/turns/list", page(&["four"], Some("more")))
            .await;
        assert_eq!(asked["limit"], 3);
        let asked = codex
            .takes("thread/turns/list", page(&["three", "one", "zero"], None))
            .await;
        assert_eq!(asked["cursor"], "more");
        let asked = codex.takes("thread/revert", as_of("native")).await;
        assert_eq!(
            asked,
            json!({ "threadId": "native", "beforeTurnId": "three" })
        );
    });
    let undone = undone.unwrap().provider_thread;
    let undone = serde_json::to_value(undone).unwrap();
    assert_eq!(undone["nativeConversationHeadRef"]["nativeId"], "one");
    assert_eq!(undone["updatedAt"], "1970-01-01T00:00:07.000Z");

    // The second time there is nothing left to forget.
    let (again, ()) = tokio::join!(runtime.rollback_thread(to_turn(&thread, 1)), async {
        codex.takes("thread/read", is("idle", "paginated")).await;
        codex.takes("thread/turns/list", page(&["one"], None)).await;
        codex.takes("thread/read", as_of("native")).await;
    });
    again.unwrap();
}

#[tokio::test]
async fn nothing_is_forgotten_when_the_turn_that_stays_is_not_there() {
    let (runtime, mut codex, thread) = started(false).await;
    let (undone, ()) = tokio::join!(runtime.rollback_thread(to_turn(&thread, 1)), async {
        codex.takes("thread/read", is("idle", "paginated")).await;
        codex
            .takes("thread/turns/list", page(&["four", "three"], None))
            .await;
    });
    undone.unwrap_err();
    // Nor when the pages go round in a circle.
    let (undone, ()) = tokio::join!(runtime.rollback_thread(to_turn(&thread, 1)), async {
        codex.takes("thread/read", is("idle", "paginated")).await;
        for _ in 0..2 {
            codex
                .takes("thread/turns/list", page(&["four"], Some("same")))
                .await;
        }
    });
    undone.unwrap_err();
    // The old history cannot be cut.
    let (undone, _) = tokio::join!(
        runtime.rollback_thread(to_turn(&thread, 1)),
        codex.takes("thread/read", is("idle", "legacy")),
    );
    undone.unwrap_err();
    // Nothing was asked for that is not answered above.
    let (read, asked) = tokio::join!(
        runtime.read_thread_snapshot(&thread),
        codex.takes("thread/read", as_of("native")),
    );
    assert_eq!(asked["includeTurns"], true);
    assert_eq!(read.unwrap().provider_payload.unwrap()["id"], "native");
}

/// Without a turn that stays, only turns of this server are forgotten: the
/// conversation may have begun in Codex itself.
#[tokio::test]
async fn a_thread_goes_back_to_where_this_server_began() {
    let (runtime, mut codex, thread) = started(false).await;
    let (undone, ()) = tokio::join!(runtime.rollback_thread(to_start(&thread)), async {
        codex
            .takes("thread/read", is("notLoaded", "paginated"))
            .await;
        // It is loaded with what Codex saved for it.
        let asked = codex.takes("thread/resume", as_of("native")).await;
        assert!(
            asked["cwd"].is_null() && asked["model"].is_null(),
            "{asked}"
        );
        let own = ["four", "three", "one", "from the terminal"];
        codex
            .takes("thread/turns/list", page(&own, Some("more")))
            .await;
        let asked = codex.takes("thread/revert", as_of("native")).await;
        assert_eq!(asked["beforeTurnId"], "one");
    });
    let undone = undone.unwrap().provider_thread;
    assert!(undone.native_conversation_head_ref.is_none());
}

#[tokio::test]
async fn a_conversation_another_server_has_goes_on_in_a_copy() {
    let (runtime, mut codex, thread) = started(true).await;
    let (undone, ()) = tokio::join!(runtime.rollback_thread(to_turn(&thread, 1)), async {
        codex
            .takes("thread/read", is("notLoaded", "paginated"))
            .await;
        let asked = codex.takes("thread/fork", as_of("copy")).await;
        assert_eq!(asked["threadId"], "native");
        assert!(asked["lastTurnId"].is_null());
        let asked = codex
            .takes("thread/turns/list", page(&["four", "three", "one"], None))
            .await;
        assert_eq!(asked["threadId"], "copy");
        let asked = codex.takes("thread/revert", as_of("copy")).await;
        assert_eq!(
            asked,
            json!({ "threadId": "copy", "beforeTurnId": "three" })
        );
    });
    let undone = undone.unwrap().provider_thread;
    let id = |thread: &ProviderThread| {
        serde_json::to_value(thread).unwrap()["nativeThreadRef"]["nativeId"].clone()
    };
    assert_eq!(id(&undone), "copy");

    // A message there starts with the same: a copy, and then that one.
    let (resumed, _) = tokio::join!(
        runtime.resume_thread(resume(&thread)),
        codex.takes("thread/fork", as_of("copy")),
    );
    let resumed = resumed.unwrap();
    assert_eq!(id(&resumed), "copy");
    assert_eq!(resumed.id, thread.id);
    let (resumed, _) = tokio::join!(
        runtime.resume_thread(resume(&resumed)),
        codex.takes("thread/resume", as_of("copy")),
    );
    assert_eq!(id(&resumed.unwrap()), "copy");
    // Codex that gives the thread itself back made no copy.
    let (resumed, _) = tokio::join!(
        runtime.resume_thread(resume(&thread)),
        codex.takes("thread/fork", as_of("native")),
    );
    resumed.unwrap_err();
}

#[tokio::test]
async fn a_fork_ends_with_the_turn_it_was_made_at() {
    let (runtime, mut codex, thread) = started(false).await;
    let fork = |turn: &str| ForkThread {
        source: thread.clone(),
        source_turns: turns(&thread).into_iter().map(from).collect(),
        turn: Some(from(json!(turn))),
        message: None,
        target_thread: from(json!("fork")),
        owner_node: None,
        model_selection: Some(selection()),
        runtime_policy: Some(policy()),
    };
    let (forked, asked) = tokio::join!(
        runtime.fork_thread(fork("turn-3")),
        codex.takes("thread/fork", as_of("copy")),
    );
    assert_eq!(asked["lastTurnId"], "three");
    assert_eq!(asked["cwd"], "/");
    let forked = serde_json::to_value(forked.unwrap()).unwrap();
    assert_eq!(forked["appThreadId"], "fork");
    let from = json!({ "providerThreadId": thread.id, "providerTurnId": "turn-3" });
    assert_eq!(forked["forkedFrom"], from);

    // Codex has no name for the second turn: two are forgotten in the copy.
    let (forked, ()) = tokio::join!(runtime.fork_thread(fork("turn-2")), async {
        let asked = codex.takes("thread/fork", as_of("copy")).await;
        assert!(asked["lastTurnId"].is_null());
        codex.takes("thread/read", is("idle", "paginated")).await;
        let asked = codex
            .takes("thread/turns/list", page(&["four"], Some("more")))
            .await;
        assert_eq!(asked["limit"], 2);
        let asked = codex
            .takes("thread/turns/list", page(&["three"], Some("rest")))
            .await;
        assert_eq!(asked["limit"], 1);
        let asked = codex.takes("thread/revert", as_of("copy")).await;
        assert_eq!(
            asked,
            json!({ "threadId": "copy", "beforeTurnId": "three" })
        );
    });
    forked.unwrap();
    runtime.fork_thread(fork("turn-9")).await.unwrap_err();
}
