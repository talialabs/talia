//! A thread leaves its app-server, so that another account can go on with it.

use std::path::Path;
use std::sync::Arc;

use serde_json::json;
use talia_provider::{Secret, SessionRuntime};

use crate::codex::{Codex, ensure, factory, native, resume, session};

#[tokio::test]
async fn a_thread_is_let_go_when_codex_says_so_and_loaded_again_after_that() {
    let (factory, mut codex) = factory(Path::new("/nowhere"), 1);
    let codex = &mut codex[0];
    let runtime = session(&factory, "codex", &json!({}), codex).await;
    assert!(runtime.features().unload_thread);
    let (thread, ()) = tokio::join!(
        runtime.ensure_thread(ensure()),
        codex.answers("thread/start", native()),
    );
    let thread = thread.unwrap();

    let unloading = {
        let (runtime, thread) = (Arc::clone(&runtime), thread.clone());
        tokio::spawn(async move { runtime.unload_thread(&thread, true).await })
    };
    codex
        .answers("thread/unsubscribe", json!({ "status": "unsubscribed" }))
        .await;

    // Codex refuses the thread until it is gone; then it is asked once more.
    let resuming = {
        let input = resume(&thread);
        let runtime = Arc::clone(&runtime);
        tokio::spawn(async move { runtime.resume_thread(input).await })
    };
    let id = codex.asked("thread/resume").await;
    let error = json!({ "code": -32600, "message": "thread native is closing; retry" });
    codex.say(json!({ "id": id, "error": error })).await;
    // Whatever could go on by itself has done so.
    for _ in 0..100 {
        tokio::task::yield_now().await;
    }
    assert!(!unloading.is_finished() && !resuming.is_finished());
    codex.closed().await;
    unloading.await.unwrap().unwrap();
    codex.answers("thread/resume", native()).await;
    resuming.await.unwrap().unwrap();

    // Nothing is waited for when there is nothing to unload.
    let (unloaded, ()) = tokio::join!(
        runtime.unload_thread(&thread, true),
        codex.answers("thread/unsubscribe", json!({ "status": "notLoaded" })),
    );
    unloaded.unwrap();
}

async fn leaves(
    runtime: &dyn SessionRuntime,
    thread: &talia_model::ProviderThread,
    codex: &mut Codex,
) {
    let (left, ()) = tokio::join!(runtime.unload_thread(thread, true), async {
        codex
            .answers("thread/unsubscribe", json!({ "status": "unsubscribed" }))
            .await;
        codex.closed().await;
    });
    left.unwrap();
}

/// Both app-servers run all the time, and each loads the thread anew when it
/// comes to its account.
#[tokio::test]
async fn a_thread_goes_to_the_second_account_and_back() {
    let home = tempfile::tempdir().unwrap();
    let (factory, codexes) = factory(home.path(), 2);
    let [mut one, mut two] = <[Codex; 2]>::try_from(codexes).ok().unwrap();
    let first = session(&factory, "codex", &json!({}), &mut one).await;
    let config = json!({ "shadowHomePath": "~/.codex-work" });
    let config = json!({ "enabled": true, "config": config });
    let second = session(&factory, "codex_work", &config, &mut two).await;

    let (thread, ()) = tokio::join!(
        first.ensure_thread(ensure()),
        one.answers("thread/start", native()),
    );
    let mut thread = thread.unwrap();
    for _round in 0..2 {
        leaves(&*first, &thread, &mut one).await;
        let (resumed, ()) = tokio::join!(
            second.resume_thread(resume(&thread)),
            two.answers("thread/resume", native()),
        );
        thread = resumed.unwrap();
        leaves(&*second, &thread, &mut two).await;
        let (resumed, ()) = tokio::join!(
            first.resume_thread(resume(&thread)),
            one.answers("thread/resume", native()),
        );
        thread = resumed.unwrap();
        assert_eq!(thread.provider_instance_id.as_str(), "codex");
    }
}

/// The variables of a policy, such as the GitHub login chosen for a checkout,
/// are set for the commands of a thread from its start.
#[tokio::test]
async fn a_thread_starts_with_the_variables_of_its_policy() {
    let (factory, mut codex) = factory(Path::new("/nowhere"), 1);
    let codex = &mut codex[0];
    let runtime = session(&factory, "codex", &json!({}), codex).await;
    let mut wanted = ensure();
    let token = Secret::new("a-token".to_owned());
    let variables = &mut wanted.runtime_policy.environment;
    variables.insert("GH_TOKEN".to_owned(), token);
    let (thread, ()) = tokio::join!(runtime.ensure_thread(wanted), async {
        let started = loop {
            let message = codex.request().await;
            if message["method"] != "config/read" {
                break message;
            }
            let none = json!({ "id": message["id"], "result": { "config": {} } });
            codex.say(none).await;
        };
        assert_eq!(started["method"], "thread/start");
        let config = &started["params"]["config"];
        assert_eq!(config["shell_environment_policy.set.GH_TOKEN"], "a-token");
        codex
            .say(json!({ "id": started["id"], "result": native() }))
            .await;
    });
    thread.unwrap();
}
