//! The cases of `tests/upstream/cases.mjs`: the refs, the files and the events
//! are those of upstream's own services (`tests/upstream/record.sh`).

use std::path::Path;

use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use talia_app::RpcError;
use talia_contracts::stored;
use talia_kernel::testing::id;
use talia_kernel::{BaselineInput, CheckpointScopes, CommandCommit, RootScopeInput};
use talia_model::{Checkpoint, CheckpointScope};

use crate::support::{Place, Server, UNDO, env, records};

/// A commit as the recorder writes it: without the ids of its events.
fn committed(commit: &CommandCommit) -> Value {
    let events = commit.events.iter().map(|event| {
        let mut event = stored::to_value(event).unwrap();
        event.as_object_mut().unwrap().remove("id").unwrap();
        event
    });
    assert!(commit.effects.is_empty() && commit.cancel_effects.is_none());
    json!({
        "commandId": commit.command_id,
        "threadId": commit.thread_id,
        "commandType": commit.command_type,
        "acceptedAt": commit.accepted_at,
        "effects": [],
        "events": events.collect::<Vec<_>>(),
    })
}

async fn replay(name: &str) {
    let expected = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream/expected");
    let expected = std::fs::read_to_string(expected.join(format!("{name}.json"))).unwrap();
    let place = Place::new();
    let case = expected.replace("$ROOT", place.root.to_str().unwrap());
    let case: Value = serde_json::from_str(&case).unwrap();
    let lines = |lines: &Value| {
        let lines = lines.as_array().unwrap().iter();
        let lines: Vec<_> = lines.map(|line| line.as_str().unwrap()).collect();
        lines.join("\n")
    };
    if case["git"] != json!(false) {
        place.sh("repo", "git init -q .");
    }
    place.sh("repo", &lines(&case["setup"]));
    let folder = case["cwd"].as_str().unwrap_or("repo");
    let cwd = place.root.join(folder);
    let (env, clock) = env();
    let checkpoints = place.checkpoints(&env, None);
    let mut answers = case["answers"].as_array().unwrap().iter();
    let millis = |time: &Value| {
        let time: talia_model::Timestamp = serde_json::from_value(time.clone()).unwrap();
        time.epoch_millis()
    };

    for (at, step) in case["steps"].as_array().unwrap().iter().enumerate() {
        let what = format!("{name}, step {at}: {step}");
        if step.get("sh").is_some() {
            place.sh(folder, &lines(&step["sh"]));
        } else if let Some(gone) = step["remove"].as_str() {
            std::fs::remove_dir_all(place.root.join(gone)).unwrap();
        } else if step.get("start").is_some() {
            let answer = answers.next().unwrap();
            let input = &answer["input"];
            clock.set_millis(millis(&input["scope"]["createdAt"])).await;
            let scope: CheckpointScope = serde_json::from_value(input["scope"].clone()).unwrap();
            let prepared = checkpoints.prepare_root_run_scope(RootScopeInput {
                thread_id: scope.thread_id.clone(),
                run_id: scope.run_id.clone().unwrap(),
                root_node_id: scope.node_id.clone(),
                provider_thread_id: scope.provider_thread_id.clone().unwrap(),
                cwd: scope.cwd.to_string(),
                created_at: scope.created_at,
            });
            assert_eq!(
                stored::to_value(&prepared.await.unwrap()).unwrap(),
                input["scope"],
                "{what}"
            );
            let baseline = checkpoints.capture_baseline(BaselineInput {
                scope,
                ordinal_within_scope: input["ordinalWithinScope"].as_u64().unwrap(),
                source_ordinal_within_scope: input["sourceOrdinalWithinScope"].as_u64(),
                project_id: id("project:p"),
                worktree_path: None,
            });
            let error = baseline.await.err();
            assert_eq!(
                error.is_some(),
                !answer["error"].is_null(),
                "{what}: {error:?}"
            );
            compare_files(&place, &cwd, answer, &what);
        } else if let Some(run) = step["capture"].as_u64() {
            let answer = answers.next().unwrap();
            clock.set_millis(millis(&answer["now"])).await;
            let records = records(&answer["records"]);
            let mut server = Server::new(env.clone(), checkpoints.clone(), records);
            let scope = answer["scopeId"].as_str().unwrap();
            let done = server.capture(&format!("run:{run}"), scope).await;
            match answer["error"].as_array() {
                None => assert!(done.is_ok(), "{what}: {done:?}"),
                Some(chain) => {
                    let cause = done.unwrap_err().cause.unwrap();
                    assert_eq!(json!(cause.to_string()), *chain.last().unwrap(), "{what}");
                }
            }
            let commits = server.sink.commits();
            assert!(commits.len() <= 1, "{what}");
            let commit = commits.first().map_or(Value::Null, committed);
            assert_eq!(commit, answer["committed"], "{what}");
            compare_files(&place, &cwd, answer, &what);
        } else if step.get("restore").is_some() || step.get("deleteStale").is_some() {
            let answer = answers.next().unwrap();
            let scope: CheckpointScope = serde_json::from_value(answer["scope"].clone()).unwrap();
            let chosen: Vec<Checkpoint> =
                serde_json::from_value(answer["checkpoints"].clone()).unwrap();
            let error = if step.get("restore").is_some() {
                let done = checkpoints.restore(UNDO, &scope, &chosen[0]).await;
                checkpoints.restore_recorded(UNDO, &scope).await;
                done.err().map(|error| messages(&error))
            } else {
                let done = checkpoints.delete_stale_refs(&scope, &chosen).await;
                // What upstream wraps it in names nothing more.
                done.err().map(|error| {
                    let wrap = "Failed to delete stale checkpoint refs for scope";
                    let wrap = format!("{wrap} {}.", scope.id);
                    [vec![wrap], messages(&error)].concat()
                })
            };
            assert_eq!(json!(error), answer["error"], "{what}");
            compare_files(&place, &cwd, answer, &what);
        } else if step.get("diffs").is_some() {
            let answer = answers.next().unwrap();
            let server = Server::new(
                env.clone(),
                checkpoints.clone(),
                records(&answer["records"]),
            );
            for asked in answer["diffs"].as_array().unwrap() {
                let input = &asked["input"];
                let answered = match server.diff(input.clone()).await {
                    Ok(mut success) => {
                        shorten(&mut success["diff"]);
                        json!({"input": input, "success": success})
                    }
                    Err(RpcError::Fail(failure)) => json!({"input": input, "failure": failure}),
                    Err(other) => panic!("{what}: {other}"),
                };
                assert_eq!(answered, *asked, "{what}");
            }
        }
    }
    assert!(answers.next().is_none());
}

/// The messages from the error down to what is under it.
fn messages(error: &dyn std::error::Error) -> Vec<String> {
    let mut chain = vec![error.to_string()];
    let mut at = error.source();
    while let Some(error) = at {
        chain.push(error.to_string());
        at = error.source();
    }
    chain
}

/// A long patch is recorded by its hash (`short` in the recorder).
fn shorten(diff: &mut Value) {
    let text = diff.as_str().unwrap();
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() > 6000 {
        let hash = Sha256::digest(text);
        let hash: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
        *diff = json!({
            "bytes": text.len(),
            "end": String::from_utf16_lossy(&units[units.len() - 60..]),
            "sha256": hash,
        });
    }
}

fn compare_files(place: &Place, cwd: &Path, answer: &Value, what: &str) {
    let expected = answer["files"].as_str().map(str::to_owned);
    let expected = expected.map(|text| text.replace(place.root.to_str().unwrap(), "$ROOT"));
    assert_eq!(place.files(cwd), expected, "{what}");
}

macro_rules! cases {
    ($($name:ident),* $(,)?) => {
        $(#[tokio::test] async fn $name() { replay(stringify!($name)).await })*

        #[test]
        fn every_recorded_case_is_replayed() {
            let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/upstream/expected");
            let files = std::fs::read_dir(folder).unwrap();
            let mut recorded: Vec<_> = files
                .map(|file| file.unwrap().file_name().into_string().unwrap())
                .collect();
            recorded.sort();
            let mut replayed = vec![$(concat!(stringify!($name), ".json")),*];
            replayed.sort();
            assert_eq!(recorded, replayed);
        }
    };
}

cases!(
    copied_baseline,
    diffs_around_a_failed_checkpoint,
    diffs_below_the_repository,
    diffs_by_how_the_run_ended,
    diffs_of_binary_files,
    diffs_of_many_files,
    diffs_of_turns,
    diffs_too_large,
    diffs_with_edits_between_the_turns,
    diffs_with_refs_gone,
    diffs_with_the_folder_gone,
    diffs_without_a_baseline,
    diffs_without_git,
    diffs_without_what_git_brought,
    edited_added_deleted_renamed_ignored,
    edits_between_the_runs,
    empty_repository,
    failed_run,
    folder_below_the_repository,
    folder_is_gone,
    folder_without_git,
    git_init_during_the_run,
    interrupted_run,
    large_and_binary_files,
    locked_ref,
    no_changes,
    no_commits,
    no_such_run,
    repeated,
    restore_a_worktree,
    restore_after_a_switch,
    restore_an_earlier_turn,
    restore_below_the_repository,
    restore_the_start,
    restore_what_is_not_there,
    restore_with_a_locked_index,
    rolled_back,
    run_started_again,
    side_chat,
    still_running,
    stop_after_the_end,
    stop_already_answered,
    submodule,
    switched_and_pulled,
    uncommitted_before_the_thread,
    unreadable_repository,
    waiting_run,
    waiting_run_with_stop,
    without_baseline,
    worktree,
);
