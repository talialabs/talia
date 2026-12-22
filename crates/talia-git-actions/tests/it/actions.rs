//! What the recorded cases cannot show: a written message, what is asked of the
//! checkout, and a client that leaves.

use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context, Result, ensure};
use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Feature, Registry, RpcError, RpcSink, SinkClosed};
use talia_git_actions::{CommitQuestion, CommitWriter, WrittenCommit};
use talia_vcs::{CheckoutLease, GitActionHost, Leases};
use tokio::sync::Notify;

use crate::fixture::Server;

#[derive(Default)]
struct Heard {
    questions: Mutex<Vec<CommitQuestion>>,
    held: Mutex<Vec<String>>,
    leases: Leases,
    refreshed: Notify,
}

fn push<T>(list: &Mutex<Vec<T>>, item: T) {
    list.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(item);
}

#[async_trait]
impl CommitWriter for Heard {
    async fn write(&self, question: CommitQuestion) -> Result<WrittenCommit, String> {
        push(&self.questions, question);
        Ok(WrittenCommit {
            subject: "Written elsewhere.\nand more".to_owned(),
            body: "\n  Why.\n".to_owned(),
            branch: Some("written branch".to_owned()),
        })
    }
}

#[async_trait]
impl GitActionHost for Heard {
    async fn hold_checkout(&self, root: &str) -> CheckoutLease {
        push(&self.held, root.to_owned());
        self.leases.checkout(root).await
    }

    async fn assert_checkout_idle(&self, _: &str, _: &str) -> Result<(), RpcError> {
        Ok(())
    }

    async fn refresh_status(&self, _: &str) {
        self.refreshed.notify_one();
    }
}

struct Host {
    heard: Arc<Heard>,
    writes: bool,
}

impl Feature for Host {
    fn name(&self) -> &'static str {
        "host"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<dyn GitActionHost>(Arc::clone(&self.heard) as Arc<dyn GitActionHost>);
        if self.writes {
            app.provides::<dyn CommitWriter>(Arc::clone(&self.heard) as Arc<dyn CommitWriter>);
        }
    }
}

const SETUP: &str = "git init -q repo && cd repo && echo a > a && git add -A && git commit -qm Start \
                     && echo b >> a";

fn payload(server: &Server, extra: Value) -> Value {
    let mut payload = json!({
        "actionId": "one",
        "cwd": format!("{}/repo", server.root),
        "action": "commit",
    });
    if let (Some(payload), Value::Object(extra)) = (payload.as_object_mut(), extra) {
        payload.extend(extra);
    }
    payload
}

#[tokio::test(flavor = "multi_thread")]
async fn a_blank_message_without_a_writer_commits_nothing() -> Result<()> {
    let server = Server::new().await?;
    server.sh(SETUP)?;
    let state = "cd repo && git rev-parse HEAD && git status --porcelain";
    let before = server.sh(state)?;
    let run = server.run(payload(&server, json!({}))).await;
    let error = &run["exit"]["cause"][0]["error"];
    ensure!(error["_tag"] == "TextGenerationError", "{run}");
    ensure!(before == server.sh(state)?);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_writer_names_the_commit_and_the_branch() -> Result<()> {
    let heard = Arc::new(Heard::default());
    let host = Host {
        heard: Arc::clone(&heard),
        writes: true,
    };
    let server = Server::with(&[&host]).await?;
    server.sh(SETUP)?;
    let run = server
        .run(payload(&server, json!({ "featureBranch": true })))
        .await;
    ensure!(run["exit"]["_tag"] == "Success", "{run}");
    let made = server.sh("cd repo && git log -1 --format='%D|%B'")?;
    ensure!(
        made.trim_end() == "HEAD -> feature/written-branch|Written elsewhere\n\nWhy.",
        "{made}"
    );
    let questions = heard
        .questions
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let question = questions.first().context("asked")?;
    ensure!(
        questions.len() == 1 && question.include_branch,
        "{questions:?}"
    );
    ensure!(question.staged_patch.contains("+b"), "{question:?}");
    let held = heard.held.lock().unwrap_or_else(PoisonError::into_inner);
    ensure!(*held == [format!("{}/repo", server.root)], "{held:?}");
    Ok(())
}

/// Says when a hook has started.
struct Watch(Arc<Notify>);

#[async_trait]
impl RpcSink for Watch {
    async fn send(&mut self, items: Vec<Value>) -> Result<(), SinkClosed> {
        if items.iter().any(|item| item["kind"] == "hook_started") {
            self.0.notify_one();
        }
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_leaves_mid_commit_leaves_the_index_as_it_was() -> Result<()> {
    let heard = Arc::new(Heard::default());
    let host = Host {
        heard: Arc::clone(&heard),
        writes: false,
    };
    let server = Server::with(&[&host]).await?;
    server.sh(SETUP)?;
    // The hook waits for a line that never comes.
    server.sh(
        "cd repo && mkfifo .git/wait && printf '#!/bin/sh\\nread line < .git/wait\\n' \
         > .git/hooks/pre-commit && chmod +x .git/hooks/pre-commit",
    )?;
    let state = "cd repo && git rev-parse HEAD && git ls-files --stage && ls .git/*.lock | wc -l";
    let before = server.sh(&format!("{state} 2>/dev/null"))?;
    let started = Arc::new(Notify::new());
    let mut sink = Watch(Arc::clone(&started));
    let typed = payload(&server, json!({ "commitMessage": "Never" }));
    tokio::select! {
        ended = server.stream(typed, &mut sink) => anyhow::bail!("ended: {ended:?}"),
        // Dropping the stream is what an interrupt does.
        () = started.notified() => {}
    }
    heard.refreshed.notified().await;
    let after = server.sh(&format!("{state} 2>/dev/null"))?;
    ensure!(before == after, "{before}\nbecame\n{after}");
    Ok(())
}
