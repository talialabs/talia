//! What the recorded cases cannot show: a written message, what is asked of the
//! checkout, and a client that leaves.

use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context, Result, ensure};
use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Feature, Registry, RpcError, RpcSink, SinkClosed};
use talia_git::WorktreeSettings;
use talia_kernel::{
    DispatchError, DispatchOptions, Dispatched, Dispatcher, ModelQuestion, SourceControlModel,
    ThreadGuard,
};
use talia_model::{ClientCommand, Command, ThreadId};
use talia_vcs::{CheckoutLease, GitActionHost, Leases};
use tokio::sync::Notify;

use crate::fixture::Server;

#[derive(Default)]
struct Heard {
    questions: Mutex<Vec<ModelQuestion>>,
    held: Mutex<Vec<String>>,
    leases: Leases,
    refreshed: Notify,
    commands: Mutex<Vec<Command>>,
}

#[async_trait]
impl Dispatcher for Heard {
    async fn dispatch(
        &self,
        command: Command,
        _: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        push(&self.commands, command);
        Ok(Dispatched {
            sequence: 1,
            events: Vec::new(),
            replayed: false,
        })
    }

    async fn lock_thread(&self, _: &ThreadId) -> ThreadGuard {
        unreachable!("a git action takes no thread lock")
    }
}

fn push<T>(list: &Mutex<Vec<T>>, item: T) {
    list.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(item);
}

#[async_trait]
impl SourceControlModel for Heard {
    async fn ask(&self, question: ModelQuestion) -> Result<Value, String> {
        push(&self.questions, question);
        Ok(json!({
            "subject": "Written elsewhere.\nand more",
            "body": "\n  Why.\n",
            "branch": "written branch",
        }))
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

    async fn invalidate_status(&self, _: &str) {}

    async fn worktree_settings(&self, _: &str) -> WorktreeSettings {
        WorktreeSettings::default()
    }

    async fn set_up_worktree(&self, _: &ThreadId, _: &str, _: &str) {}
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
        app.provides::<dyn Dispatcher>(Arc::clone(&self.heard) as Arc<dyn Dispatcher>);
        if self.writes {
            app.provides::<dyn SourceControlModel>(
                Arc::clone(&self.heard) as Arc<dyn SourceControlModel>
            );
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
async fn a_blank_message_without_a_model_commits_nothing() -> Result<()> {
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
async fn a_model_names_the_commit_and_the_branch() -> Result<()> {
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
        questions.len() == 1 && question.schema.contains(r#""branch""#),
        "{questions:?}"
    );
    ensure!(question.prompt.contains("+b"), "{question:?}");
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

/// A repository of `acme/linked` on the GitHub of our own, with a commit on a
/// new branch.
const HOSTED: &str = r#"git init -q --bare linked.git
printf '#!/bin/sh\nfor last; do :; done\nexec ${last%%%% *} "%s"\n' "$PWD/linked.git" > linked.ssh
chmod +x linked.ssh
git init -q linked && cd linked
git config core.sshCommand "$PWD/../linked.ssh"
git config ssh.variant simple
echo a > a && git add -A && git commit -qm Start
git remote add origin git@github.com:acme/linked.git
git push -qu origin main
git remote set-head origin main
git switch -qc topic && echo b >> a && git commit -qam More"#;

/// `linkCreatedPullRequest`.
#[tokio::test]
async fn a_thread_is_linked_to_the_pull_request_it_opened() -> Result<()> {
    let heard = Arc::new(Heard::default());
    let host = Host {
        heard: Arc::clone(&heard),
        writes: false,
    };
    let server = Server::with_github(&[&host]).await?;
    server.sh(HOSTED)?;
    server.project("linked", "linked", &json!([])).await?;
    server.thread("talking", "linked", None).await?;
    let done = server
        .run(json!({
            "actionId": "a",
            "cwd": format!("{}/linked", server.root),
            "action": "create_pr",
            "threadId": "talking",
        }))
        .await;
    ensure!(done["exit"]["_tag"] == "Success", "{done}");

    let commands = heard
        .commands
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let [Command::Client(command)] = &commands[..] else {
        anyhow::bail!("{commands:?}");
    };
    let mut command = serde_json::to_value::<&ClientCommand>(command)?;
    let id = command["commandId"].take();
    let id = id.as_str().context("no command id")?;
    ensure!(id.starts_with("server:pr-created-link:"), "{id}");
    assert_eq!(
        command,
        json!({
            "type": "thread.pull-request.link",
            "commandId": null,
            "threadId": "talking",
            "host": "github.com",
            "repository": "acme/linked",
            "number": 10,
            "url": "https://github.com/acme/linked/pull/10",
            "source": "created",
        })
    );
    Ok(())
}
