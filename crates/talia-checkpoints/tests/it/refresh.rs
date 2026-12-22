//! What is read again after a capture, also against upstream's own code
//! (`tests/upstream/after-run.sh`).

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::Want;
use talia_checkpoints::{RefreshPorts, Refreshes};
use talia_kernel::testing::id;
use talia_kernel::{
    Cause, CheckedOut, FileIndex, ProjectFolders, ThreadShells, VcsStatusRefresh, cause,
};
use talia_model::{ProjectId, Thread, ThreadId, ThreadRecords, ThreadShell};
use tokio::sync::Semaphore;

use crate::races::{SCOPE, server};
use crate::support::Place;

/// Notes a folder when asked, and again when it may answer: with an error.
struct Status {
    seen: Mutex<Vec<String>>,
    may_answer: Semaphore,
}

#[async_trait]
impl VcsStatusRefresh for Status {
    async fn refresh_local_status(&self, cwd: &str) -> Result<CheckedOut, Cause> {
        self.seen.lock().unwrap().push(format!("asked {cwd}"));
        self.may_answer.acquire().await.unwrap().forget();
        self.seen.lock().unwrap().push(format!("answered {cwd}"));
        Err(cause("git took too long".to_owned()))
    }
}

fn status() -> Arc<Status> {
    Arc::new(Status {
        seen: Mutex::default(),
        may_answer: Semaphore::new(0),
    })
}

fn refreshes(status: &Arc<Status>) -> Refreshes {
    Refreshes::new(RefreshPorts {
        status: Want::ready(status.clone() as _),
        ..RefreshPorts::default()
    })
}

async fn until(status: &Status, lines: usize) -> Vec<String> {
    loop {
        let seen = status.seen.lock().unwrap().clone();
        if seen.len() >= lines {
            return seen;
        }
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn a_capture_refreshes_its_folder_and_waits_for_no_answer() {
    let place = Place::with_commit();
    let cwd = place.repo().to_str().unwrap().to_owned();
    let mut server = server(&place);
    let status = status();
    server.refreshes = refreshes(&status);
    server.capture("run:1", SCOPE).await.unwrap();
    assert_eq!(until(&status, 1).await, [format!("asked {cwd}")]);

    // The next one starts beside it, also when there is nothing left to capture.
    server.stored.0.lock().unwrap().runs[0].checkpoint_id = Some(id("checkpoint:done"));
    server.capture("run:1", SCOPE).await.unwrap();
    assert_eq!(server.sink.commits().len(), 1);
    until(&status, 2).await;
    status.may_answer.add_permits(2);
    let answered = format!("answered {cwd}");
    assert_eq!(until(&status, 4).await[2..], [answered.clone(), answered]);
}

#[tokio::test]
async fn neither_a_cancelled_capture_nor_a_stopped_server_refreshes() {
    let place = Place::with_commit();
    let mut server = server(&place);
    let status = status();
    server.refreshes = refreshes(&status);
    server.cancel.cancel();
    let _ = server.capture("run:1", SCOPE).await;
    server.cancel = tokio_util::sync::CancellationToken::new();
    server.capture("run:1", SCOPE).await.unwrap();
    until(&status, 1).await;
    // Returns although the status never answers.
    server.refreshes.stop().await;
    status.may_answer.add_permits(2);
    tokio::task::yield_now().await;
    assert_eq!(status.seen.lock().unwrap().len(), 1);
}

/// Notes what is asked of it, as the recording of upstream writes it.
#[derive(Default)]
struct Asked {
    calls: Mutex<Vec<String>>,
    /// What every folder has checked out.
    checked_out: CheckedOut,
    /// A folder git cannot read.
    broken: Option<String>,
    thread: Option<ThreadShell>,
}

impl Asked {
    fn note(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }
}

#[async_trait]
impl VcsStatusRefresh for Asked {
    async fn refresh_local_status(&self, cwd: &str) -> Result<CheckedOut, Cause> {
        self.note(format!("local {cwd}"));
        match &self.broken {
            Some(broken) if broken == cwd => Err(cause("git cannot be read".to_owned())),
            _ => Ok(self.checked_out.clone()),
        }
    }

    async fn refresh_pull_request_status(&self, cwd: &str) -> Result<(), Cause> {
        self.note(format!("pull request {cwd}"));
        Ok(())
    }
}

#[async_trait]
impl FileIndex for Asked {
    async fn refresh_after_run(&self, cwd: &str) {
        self.note(format!("files {cwd} passive"));
    }
}

#[async_trait]
impl ProjectFolders for Asked {
    async fn workspace_root(&self, _project_id: &ProjectId) -> Result<Option<String>, Cause> {
        Ok(None)
    }

    async fn notice_repository(&self, project_id: &ProjectId) -> Result<(), Cause> {
        self.note(format!("repository of {project_id}"));
        Ok(())
    }
}

#[async_trait]
impl ThreadShells for Asked {
    async fn thread_shells(&self, _ids: &[ThreadId]) -> Result<Vec<ThreadShell>, Cause> {
        Ok(self.thread.clone().into_iter().collect())
    }
}

/// The list row of the thread, as far as the refreshes read it.
fn shell(thread: &Thread, branch: &Value, active_run: &Value) -> ThreadShell {
    let mut shell = serde_json::to_value(thread).unwrap();
    shell["status"] = "idle".into();
    shell["hasActionableProposedPlan"] = false.into();
    shell["itemCount"] = 0.into();
    shell["visibleItemCount"] = 0.into();
    shell["branch"] = branch.clone();
    shell["activeRunId"] = active_run.clone();
    serde_json::from_value(shell).unwrap()
}

/// Adds a tracked repository of the thread, with a checkpoint of the run if it
/// changed there.
fn track(records: &mut ThreadRecords, cwd: &str, repository: &Value) {
    let path = repository["path"].as_str().unwrap();
    let mut scope = records.checkpoint_scopes[0].clone();
    scope.id = id(&format!("scope:{path}"));
    scope.cwd = format!("{cwd}/{path}").try_into().unwrap();
    scope.repository_path = Some(path.to_owned().try_into().unwrap());
    if repository["checkpoint"] == true {
        let checkpoint = json!({
            "id": format!("checkpoint:{path}"),
            "threadId": scope.thread_id,
            "scopeId": scope.id,
            "runId": "run:1",
            "nodeId": scope.node_id,
            "parentCheckpointId": null,
            "ordinalWithinScope": 1,
            "appRunOrdinal": 1,
            "ref": "refs/t3/tracked",
            "status": "ready",
            "files": [],
            "capturedAt": "1970-01-01T00:00:02.000Z",
        });
        records
            .checkpoints
            .push(serde_json::from_value(checkpoint).unwrap());
    }
    records.checkpoint_scopes.push(scope);
}

#[tokio::test]
async fn after_a_run_the_same_is_read_again_as_upstream_reads() {
    let cases = include_str!("../upstream/after-run.json");
    let cases: Vec<Value> = serde_json::from_str(cases).unwrap();
    let expected = include_str!("../upstream/after-run.expected.json");
    let expected: Vec<Value> = serde_json::from_str(expected).unwrap();
    assert_eq!(cases.len(), expected.len());
    let field = |case: &Value, name: &str, otherwise: Value| match case.get(name) {
        Some(value) => value.clone(),
        None => otherwise,
    };
    for (case, expected) in cases.iter().zip(&expected) {
        let place = Place::with_commit();
        let cwd = place.repo().to_str().unwrap().to_owned();
        let mut server = server(&place);
        let mut calls: Vec<String> = serde_json::from_value(expected["calls"].clone()).unwrap();
        calls
            .iter_mut()
            .for_each(|call| *call = call.replace("$CWD", &cwd));
        calls.sort();

        let thread = {
            let mut records = server.stored.0.lock().unwrap();
            for repository in case["tracked"].as_array().into_iter().flatten() {
                track(&mut records, &cwd, repository);
            }
            records.thread.clone()
        };
        let branch = field(case, "threadBranch", "feature".into());
        let active_run = field(case, "activeRun", Value::Null);
        let asked = Arc::new(Asked {
            checked_out: CheckedOut {
                ref_name: field(case, "refName", "feature".into())
                    .as_str()
                    .map(str::to_owned),
                is_default_ref: case["isDefaultRef"] == true,
            },
            broken: (case["localFails"] == true).then(|| cwd.clone()),
            thread: (case["noThread"] != true).then(|| shell(&thread, &branch, &active_run)),
            ..Asked::default()
        });
        server.refreshes = Refreshes::new(RefreshPorts {
            status: Want::ready(asked.clone() as _),
            files: Want::ready(asked.clone() as _),
            projects: Want::ready(asked.clone() as _),
            shells: Want::ready(asked.clone() as _),
        });

        server.capture("run:1", SCOPE).await.unwrap();
        while asked.calls.lock().unwrap().len() < calls.len() {
            tokio::task::yield_now().await;
        }
        // Whatever else was on its way has come by then: nothing here waits.
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
        let mut seen = asked.calls.lock().unwrap().clone();
        seen.sort();
        assert_eq!(seen, calls, "{}", case["name"]);
    }
}
