//! A `GitCafe` checkout through the Git menu and a new thread: a stand-in
//! takes the host's place, and a bare repository on disk its git.

use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Result, ensure};
use async_trait::async_trait;
use serde_json::{Value, json};
use talia_pull_requests::{
    Call, Failure, Http, HttpRequest, HttpResponse, Output, Tools, Unreachable,
};

use crate::actions::{Heard, Host};
use crate::fixture::Server;

/// A `git.cafe` that lists a pull request once one was posted, and notes every
/// post.
#[derive(Default)]
struct Cafe(Mutex<Vec<Value>>);

impl Cafe {
    fn posted(&self) -> Vec<Value> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[async_trait]
impl Http for Cafe {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, Unreachable> {
        let pull = json!({
            "number": 4, "title": "More", "state": "open", "draft": false,
            "sourceBranch": "topic", "targetBranch": "main", "updatedAt": null,
            "sourceRepo": null, "closedAt": null, "mergedAt": null,
        });
        let url = request.url.split('?').next().unwrap_or_default();
        let path = url.strip_prefix("https://git.cafe/api/repos/acme/app");
        let said = match (request.method, path) {
            ("GET", Some("")) => json!({ "id": "r1", "name": "app", "defaultBranch": "main" }),
            ("POST", Some("/pulls")) => {
                let mut posted = self.0.lock().unwrap_or_else(PoisonError::into_inner);
                posted.push(request.body.unwrap_or_default());
                json!({ "number": 4 })
            }
            ("GET", Some("/pulls")) => {
                let listed: Vec<Value> = self.posted().iter().map(|_| pull.clone()).collect();
                json!({ "items": listed, "next": null })
            }
            ("GET", Some("/pulls/4")) => pull,
            _ => return Err(Unreachable),
        };
        Ok(HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: said.to_string().into_bytes(),
        })
    }
}

#[async_trait]
impl Tools for Cafe {
    async fn run(&self, _: Call) -> Result<Output, Failure> {
        Err(Failure::Missing)
    }

    fn env(&self, name: &str) -> Option<String> {
        (name == "CAFE_TOKEN").then(|| "test-token".to_owned())
    }
}

/// A checkout of `git.cafe:acme/app` with a new branch, served by a script in
/// place of `ssh`.
const ON_CAFE: &str = r#"git init -q --bare app.git
printf '#!/bin/sh\nfor last; do :; done\nexec ${last%%%% *} "%s"\n' "$PWD/app.git" > app.ssh
chmod +x app.ssh
git init -q app && cd app
git config core.sshCommand "$PWD/../app.ssh"
git config ssh.variant simple
echo a > a && git add -A && git commit -qm Start
git remote add origin git@git.cafe:acme/app.git
git push -qu origin main
git remote set-head origin main
git switch -qc topic && echo b >> a && git commit -qam More"#;

#[tokio::test(flavor = "multi_thread")]
async fn a_pull_request_is_opened_on_gitcafe_and_a_thread_started_from_it() -> Result<()> {
    let worktrees = tempfile::tempdir()?;
    let cafe = Arc::new(Cafe::default());
    let heard = Heard::in_worktrees(worktrees.path().canonicalize()?);
    let host = Host {
        heard: Arc::new(heard),
        writes: false,
    };
    let server = Server::with_hosted(&[&host], cafe.clone(), cafe.clone()).await?;
    server.sh(ON_CAFE)?;
    server.project("app", "app", &json!([])).await?;
    server.thread("talking", "app", None).await?;
    let cwd = format!("{}/app", server.root);
    let done = server
        .run(json!({
            "actionId": "a",
            "cwd": cwd,
            "action": "create_pr",
            "threadId": "talking",
        }))
        .await;
    ensure!(done["exit"]["_tag"] == "Success", "{done}");
    let said = done["items"].to_string();
    ensure!(said.contains("git.cafe/acme/app/pull"), "{said}");
    let posted = cafe.posted();
    let [new] = &posted[..] else {
        anyhow::bail!("{posted:?}");
    };
    assert_eq!(new["source"], "topic");
    assert_eq!(new["target"], "main");

    // A ref a pull request's number would name elsewhere is not followed.
    server.sh(r"cd app && git switch -q main
git push -q origin main:refs/pull/4/head
git branch -qD topic")?;
    let done = server
        .call(
            "git.preparePullRequestThread",
            json!({
                "cwd": cwd,
                "reference": "4",
                "mode": "worktree",
                "threadId": "talking",
            }),
        )
        .await;
    let worktree = done["value"]["worktreePath"].as_str().unwrap_or_default();
    ensure!(!worktree.is_empty(), "{done}");
    let head = server.sh(&format!("git -C '{worktree}' log -1 --format=%s"))?;
    ensure!(head == "More\n", "{head:?} {done}");
    Ok(())
}
