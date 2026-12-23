//! Threads in the archive of Codex.

use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_provider::AdapterError;

use super::threads::{Served, asked, causes, copy, does, fork, record, refused, resumes};
use super::{ROOT, completes};
use crate::codex::{from, native};
use crate::history::Beside;
use crate::play::{Play, soon};

async fn archives(
    play: &mut Play,
    answer: impl FnMut(&str, &Value) -> Result<Value, Value>,
) -> (Result<(), AdapterError>, Served) {
    let archive = does(play, |runtime, thread| async move {
        runtime.archive_thread(&thread).await
    });
    let served = play.codex.serves(answer).await;
    (soon(archive).await.unwrap(), served)
}

// 3352
#[tokio::test]
async fn an_archived_thread_is_taken_out_once() {
    const ARCHIVED: &str = "session saved is archived";
    // What the first resume, the unarchive and the second resume say.
    let cases = [
        (ARCHIVED, None, None),
        ("thread not found", None, None),
        (ARCHIVED, Some("thread not found"), None),
        (ARCHIVED, None, Some(ARCHIVED)),
        (ARCHIVED, None, Some("failed to load rollout")),
    ];
    for (first, unarchive, second) in cases {
        let mut play = Play::new().await;
        if second.is_some() {
            let (archived, _) = archives(&mut play, |_, _| Ok(json!({}))).await;
            archived.unwrap();
        }
        let mut tries = 0;
        let (resumed, served) = resumes(&mut play, |method, _| {
            tries += usize::from(method == "thread/resume");
            let error = match (method, tries) {
                ("thread/unarchive", _) => unarchive,
                (_, 1) => Some(first),
                _ => second,
            };
            error.map_or_else(|| Ok(native()), refused)
        })
        .await;
        let taken_out = asked(&served, "thread/unarchive").len();
        assert_eq!(taken_out, usize::from(first == ARCHIVED));
        assert_eq!(asked(&served, "thread/resume").len(), tries);
        let last = second
            .or(unarchive)
            .or((first != ARCHIVED).then_some(first));
        match last {
            None => {
                let native = resumed.unwrap().native_thread_ref.unwrap().native_id;
                assert_eq!(json!(native), ROOT.0);
            }
            Some(last) => {
                let error = causes(&resumed.unwrap_err());
                assert!(error.contains(last), "{error}");
            }
        }
        // It is out of the archive though the resume failed.
        if second.is_some() {
            assert!(!play.runtime.is_thread_archived(&play.thread));
            // It is loaded no more, so Codex is asked whether it has it there.
            let (archived, served) = archives(&mut play, |_, _| Ok(json!({ "data": [] }))).await;
            archived.unwrap();
            assert_eq!(asked(&served, "thread/archive").len(), 1);
        }
    }
}

// 3446
#[tokio::test]
async fn a_thread_is_archived_once() {
    let mut play = Play::new().await;
    play.start("Finish.", ROOT.1).await;
    completes(&mut play).await;
    for round in 0..3 {
        let (archived, served) = archives(&mut play, |_, _| Ok(json!({}))).await;
        archived.unwrap();
        assert!(asked(&served, "thread/list").is_empty());
        assert_eq!(
            asked(&served, "thread/archive").len(),
            usize::from(round == 0)
        );
        for params in asked(&served, "thread/archive") {
            assert_eq!(params, &json!({ "threadId": ROOT.0 }));
        }
        assert!(play.runtime.is_thread_archived(&play.thread));
    }
    // The next turn takes it out.
    let (resumed, _) = resumes(&mut play, |_, _| Ok(native())).await;
    resumed.unwrap();
    assert!(!play.runtime.is_thread_archived(&play.thread));
}

// 3480
#[tokio::test]
async fn an_archive_of_an_earlier_session_is_found() {
    for state in ["archived", "active", "unrelated", "unsupported"] {
        let mut play = Play::new().await;
        // This session never loaded it.
        play.thread.native_thread_ref.as_mut().unwrap().native_id = Some(from(json!("earlier")));
        let answer = |method: &str, params: &Value| {
            if method == "thread/archive" {
                return Ok(json!({}));
            }
            assert_eq!(method, "thread/list");
            assert_eq!(params["archived"], true);
            assert_eq!(params["includedThreadIds"], json!(["earlier"]));
            assert_eq!(params["limit"], 1);
            match state {
                "unsupported" => Err(json!({ "code": -32602, "message": "unknown parameter" })),
                "active" => Ok(json!({ "data": [] })),
                "archived" => Ok(json!({ "data": [{ "id": "earlier" }] })),
                _ => Ok(json!({ "data": [{ "id": "other" }] })),
            }
        };
        let (archived, served) = archives(&mut play, answer).await;
        archived.unwrap();
        assert_eq!(asked(&served, "thread/list").len(), 1);
        let archives_itself = usize::from(state != "archived");
        assert_eq!(asked(&served, "thread/archive").len(), archives_itself);
        assert!(play.runtime.is_thread_archived(&play.thread));
        let (archived, served) = archives(&mut play, answer).await;
        archived.unwrap();
        assert!(served.is_empty());
    }
}

// 3520
#[tokio::test]
async fn a_thread_codex_finds_no_more_is_not_archived_again() {
    let mut play = Play::new().await;
    play.start("Finish.", ROOT.1).await;
    completes(&mut play).await;
    let gone = "no rollout found for thread id native";
    let (archived, _) = archives(&mut play, |_, _| refused(gone)).await;
    archived.unwrap_err();
    assert!(play.runtime.is_thread_archived(&play.thread));
    let (archived, served) = archives(&mut play, |_, _| refused(gone)).await;
    archived.unwrap();
    assert!(served.is_empty());
    // A turn writes what was missing.
    play.start("More.", "more").await;
    assert!(!play.runtime.is_thread_archived(&play.thread));
}

// 3548
#[tokio::test]
async fn a_thread_a_fork_took_out_is_archived_again() {
    let mut play = Play::new().await;
    play.start("Finish.", ROOT.1).await;
    completes(&mut play).await;
    let (archived, _) = archives(&mut play, |_, _| Ok(json!({}))).await;
    archived.unwrap();
    let input = fork(&play, &record(&play, "first", 1, Some(ROOT.1)));
    let forked = does(&play, |runtime, _| async move {
        runtime.fork_thread(input).await
    });
    let mut is_archived = true;
    let serves = play.codex.serves(|method, _| {
        if method == "thread/unarchive" {
            is_archived = false;
        }
        match method == "thread/fork" && is_archived {
            true => refused("session native is archived"),
            false => Ok(copy()),
        }
    });
    serves.await;
    soon(forked).await.unwrap().unwrap();
    assert!(!play.runtime.is_thread_archived(&play.thread));
    let mut again = 0;
    for _ in 0..2 {
        // It is loaded no more, so Codex is asked first.
        let (archived, served) = archives(&mut play, |_, _| Ok(json!({ "data": [] }))).await;
        archived.unwrap();
        again += asked(&served, "thread/archive").len();
    }
    assert_eq!(again, 1);
}

/// Upstream has no such threads: another server on this machine goes on with it.
#[tokio::test]
async fn a_thread_of_another_server_is_only_unloaded() {
    let beside = |host: &mut talia_codex::Host| host.imported = Some(Arc::new(Beside));
    let mut play = Play::with(Path::new("/nowhere"), beside).await;
    let gone = json!({ "status": "notLoaded" });
    let (archived, served) = archives(&mut play, |_, _| Ok(gone.clone())).await;
    archived.unwrap();
    assert_eq!(asked(&served, "thread/unsubscribe").len(), 1);
    assert_eq!(served.len(), 1);
    assert!(!play.runtime.is_thread_archived(&play.thread));
}
