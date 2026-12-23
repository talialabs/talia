//! What the agents' `pull_request_create` asks of this crate
//! (`AgentPullRequests`), over real repositories, a `git` push that goes to a
//! bare one, and a GitHub of our own.

use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context as _, Result, ensure};
use talia_app::{Feature, Registry, Want};
use talia_kernel::{
    AgentPullRequest, AgentPullRequestError, AgentPullRequests, OpenedForAgent, PushHooks,
    UnapprovedPushHooks,
};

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
        let opened = self.opener.open_for_agent(asked).await;
        opened.map_err(|refused| match refused {
            AgentPullRequestError::Failed(message) => message,
            AgentPullRequestError::Unapproved(hooks) => format!("unapproved: {hooks:?}"),
        })
    }

    /// The hooks a push of `topic` is refused for, with `digest` approved.
    async fn unapproved(&self, digest: Option<&str>) -> Result<UnapprovedPushHooks> {
        let mut asked = self.asked(Some("topic"));
        asked.hooks = PushHooks::Approved(digest.map(str::to_owned));
        match self.opener.open_for_agent(asked).await {
            Err(AgentPullRequestError::Unapproved(hooks)) => Ok(*hooks),
            other => anyhow::bail!("not asked about: {other:?}"),
        }
    }

    /// Writes an executable hook of `one`, which its worktree shares.
    fn hook(&self, path: &str, script: &str) -> Result<()> {
        let file = format!("{}/one/.git/{path}", self.server.root);
        std::fs::write(&file, script)?;
        std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
        Ok(())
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

/// The tool links the thread after this returns: a status told now would show
/// the branch's request to an app that has no link for it yet.
#[tokio::test]
async fn the_status_is_forgotten_and_told_to_nobody_before_the_link() -> Result<()> {
    let heard = Arc::new(Heard::default());
    let host = Host {
        heard: Arc::clone(&heard),
        writes: false,
    };
    let stack = Stack::beside(&[&host]).await?;
    stack.server.sh("mkdir tree/inner")?;
    let mut asked = stack.asked(None);
    asked.cwd = format!("{}/tree/inner", stack.server.root);
    ensure!(stack.open(asked).await.map_err(anyhow::Error::msg)?.created);
    let list = |list: &Mutex<Vec<String>>| {
        let list = list.lock().unwrap_or_else(PoisonError::into_inner);
        list.clone()
    };
    ensure!(list(&heard.told).is_empty(), "{:?}", list(&heard.told));
    let inner = format!("{}/tree/inner", stack.server.root);
    ensure!(
        list(&heard.forgotten) == [inner],
        "{:?}",
        list(&heard.forgotten)
    );
    // By the name that a switch or a pull has for it.
    let held = list(&heard.held);
    ensure!(held == [format!("{}/tree", stack.server.root)], "{held:?}");
    Ok(())
}

/// `gt`, signed in to `forgejo.example.test`, which notes what it is asked and
/// lists a pull request once one was posted.
const GT: &str = r#"cat > "$PATH/gt" <<'END'
#!/bin/sh
here=${0%/*}
if [ "$1" = auth ]; then
  echo '[{"host":"https://forgejo.example.test","user":"octo","active":true}]'
  exit 0
fi
echo "$*" >> "$here/gt-log"
echo "HTTP/1.1 200" >&2
pull='{"number":3,"title":"Add b","html_url":"https://forgejo.example.test/acme/one/pulls/3","state":"open","merged":false,"head":{"ref":"topic","label":"topic","sha":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","repo":{"full_name":"acme/one"}},"base":{"ref":"main","label":"main","sha":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","repo":{"full_name":"acme/one"}}}'
case "$*" in
  *POST*) touch "$here/opened"; echo "$pull" ;;
  *pulls*) if [ -f "$here/opened" ]; then echo "[$pull]"; else echo '[]'; fi ;;
  *) echo '{"default_branch":"main","full_name":"acme/one"}' ;;
esac
END
chmod +x "$PATH/gt"
git -C one remote set-url origin git@forgejo.example.test:acme/one.git"#;

#[tokio::test]
async fn an_agent_opens_a_pull_request_on_forgejo() -> Result<()> {
    let stack = Stack::new().await?;
    stack.server.sh(GT)?;
    let opened = stack.open(stack.asked(Some("topic"))).await;
    let opened = opened.map_err(anyhow::Error::msg)?;
    ensure!(
        opened.created
            && opened.url.as_deref() == Some("https://forgejo.example.test/acme/one/pulls/3"),
        "{opened:?}"
    );
    ensure!(stack.pushed("topic")? == stack.server.sh("git -C tree rev-parse HEAD")?);
    stack
        .server
        .sh("[ $(grep -c POST \"$PATH/gt-log\") = 1 ]")?;
    ensure!(stack.requests().matches("POST").count() == 0);
    Ok(())
}

/// Upstream opens a private one there, which is not built. The refusal must not
/// send the agent to open a public one.
#[tokio::test]
async fn a_private_pull_request_on_tanstack_source_is_refused_and_not_made_public() -> Result<()> {
    let stack = Stack::new().await?;
    stack
        .server
        .sh("git -C one remote set-url origin https://source.tanstack.com/@acme/one.git")?;
    let mut asked = stack.asked(Some("topic"));
    asked.private = true;
    let refused = stack.open(asked).await.err().context("it was opened")?;
    ensure!(refused.contains("Nothing was pushed"), "{refused}");
    ensure!(!refused.contains("open a public one."), "{refused}");
    ensure!(stack.pushed("topic")?.is_empty());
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

    // A client that can be asked is told what it has to approve.
    let asked = stack.unapproved(None).await?;
    let file = format!("{}/one/.git/hooks/pre-push", stack.server.root);
    ensure!(
        asked.branch == "topic" && asked.files == [file] && asked.commands.is_empty(),
        "{asked:?}"
    );
    ensure!(stack.pushed("topic")?.is_empty());
    stack.server.sh("test ! -e hook-ran")?;

    // Nor past one that only Git's configuration defines.
    stack.server.sh("rm one/.git/hooks/pre-push
git -C one config hook.check.command true
git -C one config hook.check.event pre-push")?;
    let asked = stack.unapproved(None).await?;
    let check = ("check".to_owned(), "true".to_owned());
    ensure!(
        asked.files.is_empty() && asked.commands == [check],
        "{asked:?}"
    );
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

/// What a person approves is the contents of the named files: an edit in any
/// of them is asked about again, and nothing runs until then.
#[tokio::test]
async fn an_approval_runs_the_hooks_it_was_given_for_and_no_others() -> Result<()> {
    let stack = Stack::new().await?;
    let ran = format!("{}/hook-ran", stack.server.root);
    // As husky installs itself: a shim that hands on to a runner, which starts
    // the script of its name one folder up.
    stack.server.sh(
        "mkdir -p one/.git/hooks/_ && git -C one config core.hooksPath \
        \"$PWD/one/.git/hooks/_\"",
    )?;
    stack.hook(
        "hooks/_/pre-push",
        "#!/usr/bin/env sh\n. \"$(dirname \"$0\")/h\"\n",
    )?;
    stack.hook(
        "hooks/_/h",
        "n=$(basename \"$0\")\nexec sh \"$(dirname \"$(dirname \"$0\")\")/$n\"\n",
    )?;
    stack.hook("hooks/pre-push", &format!("echo first >> '{ran}'\n"))?;

    let first = stack.unapproved(None).await?;
    let folder = format!("{}/one/.git/hooks", stack.server.root);
    let files = [
        format!("{folder}/_/pre-push"),
        format!("{folder}/_/h"),
        format!("{folder}/pre-push"),
    ];
    ensure!(first.files == files, "{first:?}");

    // The script behind the shim changed: what was approved is not there.
    stack.hook("hooks/pre-push", &format!("echo second >> '{ran}'\n"))?;
    let second = stack.unapproved(Some(&first.digest)).await?;
    ensure!(second.digest != first.digest, "{second:?}");
    ensure!(stack.pushed("topic")?.is_empty());
    stack.server.sh("test ! -e hook-ran")?;

    let mut asked = stack.asked(Some("topic"));
    asked.hooks = PushHooks::Approved(Some(second.digest.clone()));
    let opened = stack.open(asked).await.map_err(anyhow::Error::msg)?;
    ensure!(opened.created && !opened.hooks_skipped, "{opened:?}");
    ensure!(!stack.pushed("topic")?.is_empty());
    ensure!(std::fs::read_to_string(&ran)? == "second\n");
    // The launchers it ran through are gone.
    let launchers = stack.server.sh("find . -path '*push-hooks/*'")?;
    ensure!(launchers.is_empty(), "{launchers}");
    Ok(())
}
