//! What the agents' `pull_request_create` asks of this crate
//! (`AgentPullRequests`), over real repositories, a `git` push that goes to a
//! bare one, and a GitHub of our own.

use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context as _, Result, ensure};
use talia_app::{Feature, Registry, Want};
use talia_kernel::{AgentPullRequest, AgentPullRequests, OpenedForAgent, PushHooks};

use crate::actions::{Heard, Host};
use crate::fixture::Server;

#[derive(Default)]
struct Wanted(Mutex<Option<Want<dyn AgentPullRequests>>>);

impl Feature for Wanted {
    fn name(&self) -> &'static str {
        "wanted"
    }

    fn register(&self, app: &mut Registry) {
        let wanted = app.wants::<dyn AgentPullRequests>();
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(wanted);
    }
}

/// `one`, on `main`, with `topic` checked out in `tree` and `loose` in no
/// worktree. Its origin is on GitHub, reached through an `ssh` of its own.
const REPOSITORY: &str = r#"git init -q --bare one.git
printf '#!/bin/sh\nfor last; do :; done\nexec ${last%%%% *} "%s"\n' "$PWD/one.git" > one.ssh
chmod +x one.ssh
git init -q one && cd one
git config core.sshCommand "$PWD/../one.ssh"
git config ssh.variant simple
echo a > a && git add -A && git commit -qm Start
git remote add origin git@github.com:acme/one.git
git push -qu origin main
git remote set-head origin main
git branch loose
git worktree add -q -b topic ../tree
cd ../tree && echo b >> a && git commit -qam More"#;

struct Stack {
    server: Server,
    opener: Arc<dyn AgentPullRequests>,
}

impl Stack {
    async fn new() -> Result<Self> {
        Self::beside(&[]).await
    }

    async fn beside(others: &[&dyn Feature]) -> Result<Self> {
        let wanted = Wanted::default();
        let others: Vec<_> = others.iter().copied().chain([&wanted as _]).collect();
        let server = Server::with_github(&others).await?;
        server.sh(REPOSITORY)?;
        let want = wanted.0.lock().unwrap_or_else(PoisonError::into_inner);
        let want = want.as_ref().context("nothing was wanted")?;
        let opener = Arc::clone(want.get().context("no opener")?);
        Ok(Self { server, opener })
    }

    /// From `one`, for `head`.
    fn asked(&self, head: Option<&str>) -> AgentPullRequest {
        AgentPullRequest {
            cwd: format!("{}/one", self.server.root),
            head: head.map(str::to_owned),
            title: "Add b".to_owned(),
            body: "Why.".to_owned(),
            base: None,
            draft: false,
            private: false,
            hooks: PushHooks::Run,
        }
    }

    async fn open(&self, asked: AgentPullRequest) -> Result<OpenedForAgent, String> {
        self.opener.open_for_agent(asked).await
    }

    /// The commit a branch of the remote is at; empty when there is none.
    fn pushed(&self, branch: &str) -> Result<String> {
        self.server.sh(&format!(
            "git -C one.git rev-parse -q --verify refs/heads/{branch} || true"
        ))
    }

    fn requests(&self) -> String {
        std::fs::read_to_string(format!("{}/github-log", self.server.root)).unwrap_or_default()
    }
}

#[tokio::test]
async fn a_branch_of_another_worktree_is_pushed_and_opened_with_what_the_agent_wrote() -> Result<()>
{
    let stack = Stack::new().await?;
    let opened = stack.open(stack.asked(Some("topic"))).await;
    let opened = opened.map_err(anyhow::Error::msg)?;
    ensure!(opened.created && opened.head == "topic", "{opened:?}");
    ensure!(
        opened.url.as_deref() == Some("https://github.com/acme/one/pull/10"),
        "{opened:?}"
    );
    ensure!(
        !opened.hooks_skipped && opened.stacked_on.is_none(),
        "{opened:?}"
    );
    ensure!(stack.pushed("topic")? == stack.server.sh("git -C tree rev-parse HEAD")?);
    let requests = stack.requests();
    let post = requests
        .lines()
        .find(|line| line.starts_with("POST /repos/acme/one/pulls"))
        .context("no request was made")?;
    for part in [
        r#""title":"Add b""#,
        r#""body":"Why.""#,
        r#""base":"main""#,
        r#""head":"topic""#,
    ] {
        ensure!(post.contains(part), "{post}");
    }
    ensure!(!post.contains("draft"), "{post}");

    let again = stack.open(stack.asked(Some("topic"))).await;
    let again = again.map_err(anyhow::Error::msg)?;
    ensure!(!again.created && again.url == opened.url, "{again:?}");
    ensure!(stack.requests().matches("POST /repos").count() == 1);
    Ok(())
}

/// The status is read when the request is open, and that can pull.
#[tokio::test]
async fn the_checkout_is_free_again_when_the_status_is_read() -> Result<()> {
    let heard = Arc::new(Heard {
        pulls: true,
        ..Heard::default()
    });
    let host = Host {
        heard: Arc::clone(&heard),
        writes: false,
    };
    let stack = Stack::beside(&[&host]).await?;
    stack.server.sh("mkdir tree/inner")?;
    let mut asked = stack.asked(None);
    asked.cwd = format!("{}/tree/inner", stack.server.root);
    let opened = tokio::time::timeout(std::time::Duration::from_secs(20), stack.open(asked));
    let opened = opened.await.context("it waits for itself")?;
    ensure!(opened.map_err(anyhow::Error::msg)?.created);
    // By the name that a switch or a pull has for it.
    let held = heard.held.lock().unwrap_or_else(PoisonError::into_inner);
    ensure!(*held == [format!("{}/tree", stack.server.root)], "{held:?}");
    Ok(())
}

#[tokio::test]
async fn a_draft_is_asked_of_github_as_one() -> Result<()> {
    let stack = Stack::new().await?;
    let mut asked = stack.asked(Some("topic"));
    asked.draft = true;
    asked.base = Some("release".into());
    let opened = stack.open(asked).await.map_err(anyhow::Error::msg)?;
    ensure!(opened.created, "{opened:?}");
    ensure!(
        opened.stacked_on.as_deref() == Some("release"),
        "{opened:?}"
    );
    ensure!(
        stack.requests().contains(r#""draft":true"#),
        "{}",
        stack.requests()
    );
    Ok(())
}

#[tokio::test]
async fn what_cannot_be_opened_is_refused_before_anything_is_pushed() -> Result<()> {
    let stack = Stack::new().await?;
    let mut private = stack.asked(Some("topic"));
    private.private = true;
    for (asked, message) in [
        (
            stack.asked(Some("nope")),
            "This repository has no local branch nope. Nothing was pushed.",
        ),
        (
            stack.asked(Some("loose")),
            "loose is not checked out in any worktree of this repository. Nothing was pushed. \
             Check it out in a worktree, then try again.",
        ),
        (
            private,
            "GitHub has no private pull requests. Nothing was pushed. Leave out private to open \
             a public one.",
        ),
    ] {
        let refused = stack.open(asked).await.err().context("it was opened")?;
        let expected = format!("Git manager failed in createPullRequest: {message}");
        assert_eq!(refused, expected);
    }
    ensure!(stack.pushed("topic")?.is_empty());
    ensure!(!stack.requests().contains("POST /repos"));
    Ok(())
}

#[tokio::test]
async fn a_repository_s_push_hooks_run_only_for_a_caller_that_may_run_them() -> Result<()> {
    let stack = Stack::new().await?;
    stack.server.sh(
        r#"printf '#!/bin/sh\necho ran >> "%s"\nexit 1\n' "$PWD/hook-ran" > one/.git/hooks/pre-push
chmod +x one/.git/hooks/pre-push"#,
    )?;
    let refused = stack.open(stack.asked(Some("topic"))).await;
    let refused = refused.err().context("the hook did not stop the push")?;
    ensure!(
        refused.starts_with("Git manager failed in createPullRequest: Could not push topic: ")
            && refused.contains("pre-push"),
        "{refused}"
    );
    ensure!(stack.pushed("topic")?.is_empty());
    stack.server.sh("rm hook-ran")?;

    // A client that can be asked is not pushed past them.
    let mut limited = stack.asked(Some("topic"));
    limited.hooks = PushHooks::NeedApproval;
    let refused = stack.open(limited).await.err().context("it was pushed")?;
    ensure!(refused.contains("Nothing was pushed"), "{refused}");
    ensure!(stack.pushed("topic")?.is_empty());
    stack.server.sh("test ! -e hook-ran")?;

    // Nor past one that only Git's configuration defines.
    stack.server.sh("rm one/.git/hooks/pre-push
git -C one config hook.check.command true
git -C one config hook.check.event pre-push")?;
    let mut limited = stack.asked(Some("topic"));
    limited.hooks = PushHooks::NeedApproval;
    let refused = stack.open(limited).await.err().context("it was pushed")?;
    ensure!(refused.contains("Nothing was pushed"), "{refused}");
    ensure!(stack.pushed("topic")?.is_empty());
    // One that a push does not run asks for nothing.
    stack.server.sh(
        r#"git -C one config --replace-all hook.check.event pre-commit
printf '#!/bin/sh\necho ran >> "%s"\nexit 1\n' "$PWD/hook-ran" > one/.git/hooks/pre-push
chmod +x one/.git/hooks/pre-push"#,
    )?;

    let mut limited = stack.asked(Some("topic"));
    limited.hooks = PushHooks::Off;
    let opened = stack.open(limited).await.map_err(anyhow::Error::msg)?;
    ensure!(opened.created && opened.hooks_skipped, "{opened:?}");
    ensure!(!stack.pushed("topic")?.is_empty());
    stack.server.sh("test ! -e hook-ran")?;
    Ok(())
}
