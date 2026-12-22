//! The pull of projects nobody has open, against what upstream's
//! `autoPullProjects` does to the same repositories (`upstream/auto-pull.sh`),
//! and talia's own conditions.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result};
use serde_json::{Value, json};
use talia_app::{Feature, Registry};
use talia_kernel::BackgroundWork;
use talia_store::Query as _;

use crate::fixture::Server;

const EVERY: Duration = Duration::from_secs(77);

fn settings(extra: Value) -> Value {
    let mut settings = json!({
        "defaultAutoPull": true,
        "automaticGitFetchInterval": 77_000,
    });
    if let (Value::Object(settings), Value::Object(extra)) = (&mut settings, extra) {
        settings.extend(extra);
    }
    settings
}

/// What became of a project's folder, as the recording says it.
fn state(server: &Server, folder: &str) -> Value {
    if !Path::new(&server.root).join(folder).exists() {
        return json!("missing");
    }
    let head = server.output(&format!("git -C {folder} log -1 --format=%s"));
    let changes = server.output(&format!(
        "git -C {folder} status --porcelain --untracked-files=all"
    ));
    match (head, changes) {
        (Ok(head), Ok(changes)) => json!({ "head": head.trim(), "changes": changes }),
        _ => json!("not a repository"),
    }
}

#[tokio::test]
async fn projects_are_pulled_as_upstream_pulls_them() -> Result<()> {
    let recording: Value = serde_json::from_str(include_str!("../upstream/auto-pull.json"))?;
    let expected: Value =
        serde_json::from_str(include_str!("../upstream/auto-pull.expected.json"))?;
    let disabled: Value = recording["disabled"]
        .as_array()
        .context("disabled")?
        .iter()
        .map(|id| {
            (
                id.as_str().unwrap_or_default().to_owned(),
                json!({ "defaultAutoPull": false }),
            )
        })
        .collect::<serde_json::Map<_, _>>()
        .into();
    let overrides = json!({ "projectSettingsOverrides": disabled });
    let (server, mut ticks) = Server::ticking(settings(overrides), EVERY, &[]).await?;
    for line in recording["setup"].as_array().context("setup")? {
        server.sh(line.as_str().context("a line")?)?;
    }
    let projects = recording["projects"].as_array().context("projects")?;
    for project in projects {
        let id = project["id"].as_str().context("id")?;
        let folder = project["folder"].as_str().context("folder")?;
        server.project(id, folder, &json!([])).await?;
    }
    server.start().await?;
    ticks.asleep(1).await;
    for project in projects {
        let id = project["id"].as_str().context("id")?;
        let folder = project["folder"].as_str().context("folder")?;
        assert_eq!(state(&server, folder), expected[id], "{id}");
    }
    Ok(())
}

/// `origin`, a clone `repo` of it behind by the commit `two`, and nothing else.
fn behind(server: &Server) -> Result<()> {
    server.sh("git init -q --bare origin.git && git clone -q origin.git seed 2>/dev/null")?;
    server.sh("cd seed && echo one > a && git add a && git commit -qm one && git push -q origin HEAD:main")?;
    server.sh(
        "git -C origin.git symbolic-ref HEAD refs/heads/main && git clone -q origin.git repo",
    )?;
    push(server, "two")
}

fn push(server: &Server, subject: &str) -> Result<()> {
    server.sh(&format!(
        "cd seed && git commit -q --allow-empty -m {subject} && git push -q origin HEAD:main"
    ))
}

fn head(server: &Server, folder: &str) -> Result<String> {
    let head = server.output(&format!("git -C {folder} log -1 --format=%s"))?;
    Ok(head.trim().to_owned())
}

#[tokio::test]
async fn a_checkout_where_a_run_works_is_left_until_it_ends() -> Result<()> {
    let (server, mut ticks) = Server::ticking(settings(json!({})), EVERY, &[]).await?;
    behind(&server)?;
    server.project("p", "repo", &json!([])).await?;
    server.thread("t", "p", None, "running").await?;
    server.start().await?;
    ticks.asleep(1).await;
    assert_eq!(head(&server, "repo")?, "one");

    let done = server.store.write(|tx| {
        tx.run(
            "UPDATE orchestration_v2_projection_runs SET status = 'completed'",
            [],
        )
    });
    done.await?;
    ticks.tick().await;
    assert_eq!(head(&server, "repo")?, "two");
    Ok(())
}

#[tokio::test]
async fn a_pull_that_failed_is_not_tried_again_at_once() -> Result<()> {
    let every = Duration::from_secs(10);
    let extra = json!({ "automaticGitFetchInterval": 10_000 });
    let (server, mut ticks) = Server::ticking(settings(extra), every, &[]).await?;
    behind(&server)?;
    server.sh("touch repo/.git/index.lock")?;
    server.project("p", "repo", &json!([])).await?;
    server.start().await?;
    ticks.asleep(1).await;
    assert_eq!(head(&server, "repo")?, "one");

    // Thirty seconds after a failure, so not at the next interval nor the one after.
    server.sh("rm repo/.git/index.lock")?;
    ticks.tick().await;
    ticks.tick().await;
    assert_eq!(head(&server, "repo")?, "one");
    ticks.tick().await;
    assert_eq!(head(&server, "repo")?, "two");
    Ok(())
}

#[tokio::test]
async fn with_fetching_off_it_looks_once_at_what_it_has() -> Result<()> {
    let every = Duration::from_secs(30);
    let extra = json!({ "automaticGitFetchInterval": 0 });
    let (server, mut ticks) = Server::ticking(settings(extra), every, &[]).await?;
    behind(&server)?;
    server.sh("git clone -q origin.git fetched && git -C fetched reset -q --hard HEAD~1")?;
    server.project("p", "repo", &json!([])).await?;
    server.project("q", "fetched", &json!([])).await?;
    server.start().await?;
    ticks.asleep(1).await;
    // `repo` never fetched `two`; `fetched` had.
    assert_eq!(head(&server, "repo")?, "one");
    assert_eq!(head(&server, "fetched")?, "two");

    server.sh("git -C repo fetch -q")?;
    ticks.tick().await;
    assert_eq!(head(&server, "repo")?, "one");
    Ok(())
}

/// Whether the host and the clients allow work nobody asked for.
#[derive(Clone, Default)]
pub struct Switches {
    host: Arc<AtomicBool>,
    status: Arc<AtomicBool>,
}

impl BackgroundWork for Switches {
    fn host_work(&self) -> bool {
        self.host.load(Ordering::SeqCst)
    }

    fn status_work(&self, _: &str) -> bool {
        self.status.load(Ordering::SeqCst)
    }
}

impl Feature for Switches {
    fn name(&self) -> &'static str {
        "switches"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<dyn BackgroundWork>(Arc::new(self.clone()));
    }
}

/// The start pulls whatever the host says; an interval asks it.
#[tokio::test]
async fn a_host_that_holds_work_back_holds_the_intervals_back() -> Result<()> {
    let switches = Switches::default();
    let (server, mut ticks) = Server::ticking(settings(json!({})), EVERY, &[&switches]).await?;
    behind(&server)?;
    server.project("p", "repo", &json!([])).await?;
    server.start().await?;
    ticks.asleep(1).await;
    assert_eq!(head(&server, "repo")?, "two");

    push(&server, "three")?;
    ticks.tick().await;
    assert_eq!(head(&server, "repo")?, "two");
    switches.host.store(true, Ordering::SeqCst);
    ticks.tick().await;
    assert_eq!(head(&server, "repo")?, "three");
    Ok(())
}

/// Waits for a file that a hook makes, not for ever.
async fn made(path: &str) {
    let began = std::time::Instant::now();
    while !Path::new(path).exists() {
        assert!(
            began.elapsed() < Duration::from_secs(60),
            "{path} was never made"
        );
        tokio::task::yield_now().await;
    }
}

/// A switch of branch holds the checkout; a second project, whose hook takes
/// a second after its pull, shows that the pass has been at both.
#[tokio::test(flavor = "multi_thread")]
async fn a_checkout_that_a_switch_holds_is_pulled_after_it() -> Result<()> {
    let extra = json!({ "automaticGitFetchInterval": 77_000 });
    let (server, mut ticks) = Server::ticking(settings(extra), EVERY, &[]).await?;
    behind(&server)?;
    server.sh("git clone -q origin.git witness && git -C witness reset -q --hard HEAD~1")?;
    server.sh(
        "printf '#!/bin/sh\\ntouch ../switching\\nwhile [ ! -e ../go ]; do sleep 0.02; done\\n' \
         > repo/.git/hooks/post-checkout",
    )?;
    server.sh(
        "printf '#!/bin/sh\\nsleep 1\\ntouch ../merged\\n' > witness/.git/hooks/post-merge \
         && chmod +x repo/.git/hooks/post-checkout witness/.git/hooks/post-merge",
    )?;
    server.project("p", "repo", &json!([])).await?;
    server.project("w", "witness", &json!([])).await?;

    let cwd = format!("{}/repo", server.root);
    let app = Arc::clone(&server.app);
    let request =
        talia_app::RpcRequest::local("vcs.switchRef", json!({ "cwd": cwd, "refName": "main" }));
    let mut request = request;
    Arc::make_mut(&mut request.session).scopes = ["orchestration:operate".to_owned()].into();
    let switch = tokio::spawn(async move { app.rpc.call(request).await.map(drop) });
    made(&format!("{}/switching", server.root)).await;

    server.start().await?;
    made(&format!("{}/merged", server.root)).await;
    assert_eq!(head(&server, "repo")?, "one");

    server.sh("touch go")?;
    ticks.asleep(1).await;
    assert_eq!(head(&server, "repo")?, "two");
    switch.await?.ok().context("the switch")?;
    Ok(())
}

/// A followed folder is read once, and fetched again only while a client that
/// shows it is there to see (`shouldRunScopeWork`).
#[tokio::test]
async fn a_followed_folder_is_fetched_again_only_while_someone_looks() -> Result<()> {
    let switches = Switches::default();
    let extra = json!({ "defaultAutoPull": false });
    let (server, mut ticks) = Server::ticking(settings(extra), EVERY, &[&switches]).await?;
    behind(&server)?;
    server.project("p", "repo", &json!([])).await?;
    server.start().await?;
    let cwd = format!("{}/repo", server.root);
    let _shown = server.subscribe("subscribeVcsStatus", json!({ "cwd": cwd }));
    // The pull worker and the poll of `repo`.
    ticks.asleep(2).await;
    let fetched = || server.output("git -C repo log -1 --format=%s origin/main");
    assert_eq!(fetched()?.trim(), "two");

    push(&server, "three")?;
    ticks.tick().await;
    assert_eq!(fetched()?.trim(), "two");
    switches.status.store(true, Ordering::SeqCst);
    ticks.tick().await;
    assert_eq!(fetched()?.trim(), "three");
    Ok(())
}
