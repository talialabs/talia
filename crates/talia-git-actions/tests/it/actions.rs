//! What the recorded cases cannot show: a written message, what is asked of the
//! checkout, and a client that leaves.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context, Result, ensure};
use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Feature, Registry, RpcError, RpcSink, SinkClosed};
use talia_git::WorktreeSettings;
use talia_kernel::{
    DispatchError, DispatchOptions, Dispatched, Dispatcher, FolderLease, ImportedWork,
    ModelQuestion, SourceControlModel, ThreadGuard,
};
use talia_model::{ClientCommand, Command, ThreadId};
use talia_vcs::{GitActionHost, Leases};
use tokio::sync::Notify;

use crate::fixture::Server;

#[derive(Default)]
pub struct Heard {
    questions: Mutex<Vec<ModelQuestion>>,
    pub held: Mutex<Vec<String>>,
    leases: Leases,
    refreshed: Notify,
    /// The folders whose status was read again and told to who follows it.
    pub told: Mutex<Vec<String>>,
    /// The folders whose status was only forgotten.
    pub forgotten: Mutex<Vec<String>>,
    commands: Mutex<Vec<Command>>,
    /// Refuses a checkout, as while a run works in it.
    busy: bool,
    worktrees: PathBuf,
    set_up: Mutex<Vec<String>>,
    /// Another agent than Claude is the writer.
    pub not_claude: bool,
}

impl Heard {
    /// One that keeps new worktrees under `worktrees`.
    pub fn in_worktrees(worktrees: PathBuf) -> Self {
        Self {
            worktrees,
            ..Self::default()
        }
    }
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
    fn claude_writes(&self, _: Option<&str>) -> bool {
        !self.not_claude
    }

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
    async fn hold_checkout(&self, root: &str) -> FolderLease {
        push(&self.held, root.to_owned());
        self.leases.checkout(root).await
    }

    async fn hold_for_action(&self, root: &str) -> FolderLease {
        push(&self.held, root.to_owned());
        self.leases.action(root).await
    }

    async fn hold_local_changes(&self, root: &str) -> FolderLease {
        self.leases.local_changes(root).await
    }

    async fn assert_checkout_idle(&self, operation: &str, _: &str) -> Result<(), RpcError> {
        match self.busy {
            true => Err(RpcError::Fail(json!({ "busy": operation }))),
            false => Ok(()),
        }
    }

    async fn refresh_status(&self, cwd: &str) {
        push(&self.told, cwd.to_owned());
        self.refreshed.notify_one();
    }

    async fn invalidate_status(&self, cwd: &str) {
        push(&self.forgotten, cwd.to_owned());
    }

    async fn worktree_settings(&self, _: &str) -> WorktreeSettings {
        WorktreeSettings {
            default_directory: self.worktrees.clone(),
            ..WorktreeSettings::default()
        }
    }

    async fn set_up_worktree(&self, thread: &ThreadId, folder: &str, worktree: &str) {
        push(&self.set_up, format!("{thread} {folder} {worktree}"));
    }
}

pub struct Host {
    pub heard: Arc<Heard>,
    pub writes: bool,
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

/// The repository's instructions for Claude go to no other provider.
#[tokio::test]
async fn claudes_instructions_go_to_claude_alone() -> Result<()> {
    for not_claude in [true, false] {
        let heard = Arc::new(Heard {
            not_claude,
            ..Heard::default()
        });
        let host = Host {
            heard: Arc::clone(&heard),
            writes: true,
        };
        let server = Server::with(&[&host]).await?;
        server.sh(SETUP)?;
        server.sh("cd repo && echo for-every-agent > AGENTS.md && echo for-claude > CLAUDE.md")?;
        let run = server.run(payload(&server, json!({}))).await;
        ensure!(run["exit"]["_tag"] == "Success", "{run}");
        let questions = heard
            .questions
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let asked = &questions.first().context("asked")?.prompt;
        ensure!(
            asked.contains("Local AGENTS.md:\nfor-every-agent"),
            "{asked}"
        );
        let named = asked.contains("Local CLAUDE.md:\nfor-claude");
        ensure!(named != not_claude, "{asked}");
    }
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

/// Nothing may start on a branch that a commit is moving; a push can take long
/// and changes no files.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_waits_for_a_commit_and_starts_during_the_push() -> Result<()> {
    let heard = Arc::new(Heard::default());
    let host = Host {
        heard: Arc::clone(&heard),
        writes: false,
    };
    let server = Server::with(&[&host]).await?;
    server.sh(SETUP)?;
    server.sh("git init -q --bare one.git; mkfifo started go; cd repo; \
         git remote add origin ../one.git; git push -qu origin main; \
         for hook in pre-commit pre-push; do \
         printf '#!/bin/sh\\necho %s > ../started\\nread line < ../go\\n' $hook \
         > .git/hooks/$hook; chmod +x .git/hooks/$hook; done")?;
    let typed = json!({ "action": "commit_push", "commitMessage": "Typed" });
    let mut action = std::pin::pin!(server.run(payload(&server, typed)));
    let folder = format!("{}/repo", server.root);
    let hook = || tokio::fs::read_to_string(format!("{}/started", server.root));
    let go_on = || tokio::fs::write(format!("{}/go", server.root), "\n");
    let others = async {
        ensure!(hook().await? == "pre-commit\n");
        let checkouts = [folder.clone()];
        let mut turn = std::pin::pin!(heard.leases.start_turn(&folder, &checkouts));
        tokio::select! {
            biased;
            _ = turn.as_mut() => anyhow::bail!("it started during the commit"),
            () = async { while heard.leases.waiting() == 0 { tokio::task::yield_now().await } } => {}
        }
        go_on().await?;
        ensure!(hook().await? == "pre-push\n");
        let turn = tokio::time::timeout(std::time::Duration::from_secs(20), turn);
        drop(turn.await.context("it waited for the push")?);
        go_on().await?;
        Ok(())
    };
    tokio::select! {
        ended = action.as_mut() => anyhow::bail!("{ended}"),
        others = others => others?,
    }
    let run = action.await;
    ensure!(run["exit"]["_tag"] == "Success", "{run}");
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

/// A checkout of `gitlab.com:acme/group/app` with a new branch, and a `glab`
/// which lists a merge request once one was posted.
const ON_GITLAB: &str = r#"git init -q --bare app.git
printf '#!/bin/sh\nfor last; do :; done\nexec ${last%%%% *} "%s"\n' "$PWD/app.git" > app.ssh
cat > "$PATH/glab" <<'GLAB'
#!/bin/sh
here=${0%/*}
case "$*" in
  "mr list"*)
    if [ -f "$here/opened" ]; then
      echo '[{"iid":4,"title":"More","web_url":"https://gitlab.com/acme/group/app/-/merge_requests/4","source_branch":"topic","target_branch":"main","state":"opened","source_project_id":7,"target_project_id":7}]'
    else echo '[]'; fi ;;
  "api projects/:fullpath") echo '{"id":7,"path":"app","default_branch":"main"}' ;;
  "api --method POST"*) cat > "$here/description"; touch "$here/opened"; echo '{}' ;;
  *) echo "no such command: $*" >&2; exit 1 ;;
esac
GLAB
chmod +x app.ssh "$PATH/glab"
git init -q app && cd app
git config core.sshCommand "$PWD/../app.ssh"
git config ssh.variant simple
echo a > a && git add -A && git commit -qm Start
git remote add origin git@gitlab.com:acme/group/app.git
git push -qu origin main
git remote set-head origin main
git switch -qc topic && echo b >> a && git commit -qam More"#;

/// The project is in a subgroup: the thread's link names its whole path.
#[tokio::test]
async fn a_merge_request_is_opened_on_gitlab() -> Result<()> {
    let heard = Arc::new(Heard::default());
    let host = Host {
        heard: Arc::clone(&heard),
        writes: false,
    };
    let server = Server::with_github(&[&host]).await?;
    server.sh(ON_GITLAB)?;
    server.project("app", "app", &json!([])).await?;
    server.thread("talking", "app", None).await?;
    let done = server
        .run(json!({
            "actionId": "a",
            "cwd": format!("{}/app", server.root),
            "action": "create_pr",
            "threadId": "talking",
        }))
        .await;
    ensure!(done["exit"]["_tag"] == "Success", "{done}");
    let said = done["items"].to_string();
    ensure!(said.contains("/-/merge_requests/4"), "{said}");
    server.sh("test -f \"$PATH/description\"")?;

    let commands = heard
        .commands
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let [Command::Client(command)] = &commands[..] else {
        anyhow::bail!("{commands:?}");
    };
    let command = serde_json::to_value::<&ClientCommand>(command)?;
    assert_eq!(command["host"], "gitlab.com");
    assert_eq!(command["repository"], "acme/group/app");
    assert_eq!(command["number"], 4);
    Ok(())
}

/// GitLab's template, not the one that lies there for GitHub.
#[tokio::test]
async fn a_merge_request_follows_gitlabs_template() -> Result<()> {
    let server = Server::with_github(&[&Host {
        heard: Arc::default(),
        writes: false,
    }])
    .await?;
    server.sh(ON_GITLAB)?;
    server.sh(
        r###"cd app && git switch -q main && mkdir -p .gitlab/merge_request_templates .github
echo "## Of the merge request" > .gitlab/merge_request_templates/Default.md
echo "## Of the pull request" > .github/pull_request_template.md
git add -A && git commit -qm Templates && git push -q origin main
git switch -q topic && git rebase -q main"###,
    )?;
    let done = server
        .run(json!({
            "actionId": "a",
            "cwd": format!("{}/app", server.root),
            "action": "create_pr",
        }))
        .await;
    ensure!(done["exit"]["_tag"] == "Success", "{done}");
    let asked = server.sh("cat asked")?;
    ensure!(asked.contains("## Of the merge request"), "{asked}");
    ensure!(!asked.contains("## Of the pull request"), "{asked}");
    Ok(())
}

/// A checkout of `bitbucket.org:acme/app` with a new branch, served by a
/// script in place of `ssh`.
const ON_BITBUCKET: &str = r#"git init -q --bare app.git
printf '#!/bin/sh\nfor last; do :; done\nexec ${last%%%% *} "%s"\n' "$PWD/app.git" > app.ssh
chmod +x app.ssh
git init -q app && cd app
git config core.sshCommand "$PWD/../app.ssh"
git config ssh.variant simple
echo a > a && git add -A && git commit -qm Start
git remote add origin git@bitbucket.org:acme/app.git
git push -qu origin main
git remote set-head origin main
git switch -qc topic && echo b >> a && git commit -qam More"#;

/// A Bitbucket that lists a pull request once one was posted, and notes every
/// post.
async fn bitbucket(posted: Arc<Mutex<Vec<Value>>>) -> Result<String> {
    use axum::extract::Request;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}/2.0", listener.local_addr()?);
    let answer = move |request: Request| {
        let posted = Arc::clone(&posted);
        async move {
            let (parts, body) = request.into_parts();
            let body = axum::body::to_bytes(body, 1 << 20)
                .await
                .unwrap_or_default();
            let mut posted = posted.lock().unwrap_or_else(PoisonError::into_inner);
            let pull = json!({
                "id": 4, "title": "More", "state": "OPEN",
                "source": { "branch": { "name": "topic" },
                            "repository": { "full_name": "acme/app" } },
                "destination": { "branch": { "name": "main" },
                                 "repository": { "full_name": "acme/app" } },
                "created_on": "2026-01-01T00:00:00+00:00",
                "updated_on": "2026-01-01T00:00:00+00:00",
                "links": { "html": { "href": "https://bitbucket.org/acme/app/pull-requests/4" } },
            });
            let path = parts.uri.path();
            let said = if parts.method == "POST" {
                posted.push(serde_json::from_slice(&body).unwrap_or_default());
                pull
            } else if path.ends_with("/pullrequests") {
                let listed: Vec<Value> = posted.iter().map(|_| pull.clone()).collect();
                json!({ "values": listed })
            } else if path.ends_with("/repositories/acme/app") {
                json!({ "full_name": "acme/app", "mainbranch": { "name": "main" }, "links": {} })
            } else {
                json!({})
            };
            axum::Json(said)
        }
    };
    let router = axum::Router::new().fallback(answer);
    tokio::spawn(async move { axum::serve(listener, router).await });
    Ok(base)
}

#[tokio::test]
async fn a_pull_request_is_opened_on_bitbucket() -> Result<()> {
    let heard = Arc::new(Heard::default());
    let host = Host {
        heard: Arc::clone(&heard),
        writes: false,
    };
    let posted = Arc::new(Mutex::new(Vec::new()));
    let api = bitbucket(Arc::clone(&posted)).await?;
    let server = Server::with_environment(
        &[&host],
        &[
            ("T3CODE_BITBUCKET_API_BASE_URL", api.as_str()),
            ("T3CODE_BITBUCKET_ACCESS_TOKEN", "test-token"),
        ],
    )
    .await?;
    server.sh(ON_BITBUCKET)?;
    server.project("app", "app", &json!([])).await?;
    server.thread("talking", "app", None).await?;
    let done = server
        .run(json!({
            "actionId": "a",
            "cwd": format!("{}/app", server.root),
            "action": "create_pr",
            "threadId": "talking",
        }))
        .await;
    ensure!(done["exit"]["_tag"] == "Success", "{done}");
    let said = done["items"].to_string();
    ensure!(said.contains("/pull-requests/4"), "{said}");
    let posted = posted.lock().unwrap_or_else(PoisonError::into_inner);
    let [new] = &posted[..] else {
        anyhow::bail!("{posted:?}");
    };
    assert_eq!(new["source"]["branch"]["name"], "topic");
    assert_eq!(new["destination"]["branch"]["name"], "main");

    let commands = heard
        .commands
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let [Command::Client(command)] = &commands[..] else {
        anyhow::bail!("{commands:?}");
    };
    let command = serde_json::to_value::<&ClientCommand>(command)?;
    assert_eq!(command["host"], "bitbucket.org");
    assert_eq!(command["repository"], "acme/app");
    assert_eq!(command["number"], 4);
    Ok(())
}

/// `HOSTED`, and its new branch as pull request 3, gone from here.
fn propose(server: &Server) -> Result<()> {
    server.sh(HOSTED)?;
    server.sh(
        r#"cd linked && git push -q origin topic topic:refs/pull/3/head
printf '{"pulls":[{"number":3,"repo":"acme/linked","title":"More","head":"topic","base":"main","sha":"%s"}]}' \
  "$(git rev-parse topic)" > ../github.json
git switch -q main && git branch -qD topic"#,
    )?;
    Ok(())
}

fn prepare(server: &Server, mode: &str) -> Value {
    json!({
        "cwd": format!("{}/linked", server.root),
        "reference": "3",
        "mode": mode,
        "threadId": "talking",
    })
}

const PREPARE: &str = "git.preparePullRequestThread";

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_with_a_run_in_it_keeps_its_branch() -> Result<()> {
    let worktrees = tempfile::tempdir()?;
    let heard = Arc::new(Heard {
        busy: true,
        worktrees: worktrees.path().canonicalize()?,
        ..Heard::default()
    });
    let host = Host {
        heard: Arc::clone(&heard),
        writes: false,
    };
    let server = Server::with_github(&[&host]).await?;
    propose(&server)?;
    let refused = server.call(PREPARE, prepare(&server, "local")).await;
    ensure!(
        refused["cause"][0]["error"]["busy"] == "GitWorkflowService.preparePullRequestThread",
        "{refused}"
    );
    let folder = format!("{}/linked", server.root);
    let state = "cd linked && git branch --show-current && git branch --list topic";
    ensure!(server.sh(state)? == "main\n");
    let held = || {
        let held = heard.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.clone()
    };
    ensure!(held() == [folder.as_str()], "{:?}", held());

    // A worktree of its own is nobody else's, and the thread's script runs there.
    let made = server.call(PREPARE, prepare(&server, "worktree")).await;
    let path = made["value"]["worktreePath"].as_str().context("a path")?;
    ensure!(held().len() == 1, "{:?}", held());
    let set_up = || {
        let set_up = heard.set_up.lock().unwrap_or_else(PoisonError::into_inner);
        set_up.clone()
    };
    ensure!(
        set_up() == [format!("talking {folder} {path}")],
        "{:?}",
        set_up()
    );
    // Nothing is new there the second time.
    let again = server.call(PREPARE, prepare(&server, "worktree")).await;
    ensure!(again["value"] == made["value"], "{again}");
    ensure!(set_up().len() == 1, "{:?}", set_up());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_checkout_ends_well_without_its_client() -> Result<()> {
    let heard = Arc::new(Heard::default());
    let host = Host {
        heard: Arc::clone(&heard),
        writes: false,
    };
    let server = Server::with_github(&[&host]).await?;
    propose(&server)?;
    tokio::select! {
        biased;
        ended = server.call(PREPARE, prepare(&server, "local")) => anyhow::bail!("{ended}"),
        () = std::future::ready(()) => {}
    }
    heard.refreshed.notified().await;
    let state = server.sh("cd linked && git status --porcelain --branch")?;
    ensure!(state == "## topic...origin/topic\n", "{state}");
    Ok(())
}

/// The folders of a server that the data was imported from.
#[derive(Clone, Default)]
struct Beside(Arc<Mutex<Vec<PathBuf>>>);

impl Beside {
    fn uses(&self, folders: &[&str]) {
        let folders = folders.iter().map(PathBuf::from).collect();
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = folders;
    }
}

impl ImportedWork for Beside {
    fn has_thread(&self, _: &ThreadId) -> bool {
        false
    }

    fn has_native_session(&self, _: &str) -> bool {
        false
    }

    fn has_folder(&self, folder: &Path) -> bool {
        let folders = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        folders.iter().any(|one| one.starts_with(folder))
    }
}

impl Feature for Beside {
    fn name(&self) -> &'static str {
        "beside"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<dyn ImportedWork>(Arc::new(self.clone()));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worktree_of_the_other_server_stays_as_it_is() -> Result<()> {
    let worktrees = tempfile::tempdir()?;
    let heard = Arc::new(Heard {
        worktrees: worktrees.path().canonicalize()?,
        ..Heard::default()
    });
    let host = Host {
        heard: Arc::clone(&heard),
        writes: false,
    };
    let beside = Beside::default();
    let server = Server::with_github(&[&host, &beside]).await?;
    propose(&server)?;
    let set_up = || {
        let set_up = heard.set_up.lock().unwrap_or_else(PoisonError::into_inner);
        set_up.len()
    };
    let made = server.call(PREPARE, prepare(&server, "worktree")).await;
    let path = made["value"]["worktreePath"].as_str().context("a path")?;
    ensure!(set_up() == 1);
    // The pull request goes on, and the branch here follows nothing.
    server.sh(&format!(
        r#"cd linked && git switch -q --detach topic && git commit -q --allow-empty -m Later
git push -q origin HEAD:topic HEAD:refs/pull/3/head
printf '{{"pulls":[{{"number":3,"repo":"acme/linked","title":"More","head":"topic","base":"main","sha":"%s"}}]}}' \
  "$(git rev-parse HEAD)" > ../github.json
git switch -q main && git -C '{path}' branch -q --unset-upstream"#
    ))?;
    let state = format!(
        "git -C '{path}' log -1 --format=%s && git -C '{path}' status --porcelain --branch"
    );
    let before = server.sh(&state)?;
    ensure!(before == "More\n## topic\n", "{before}");

    beside.uses(&[path]);
    let theirs = server.call(PREPARE, prepare(&server, "worktree")).await;
    ensure!(theirs["value"]["worktreePath"] == path, "{theirs}");
    // What the page warns about.
    ensure!(theirs["value"]["isOnPullRequestHead"] == false, "{theirs}");
    ensure!(server.sh(&state)? == before);
    ensure!(set_up() == 1);

    // One of this server's own is moved, as upstream does.
    beside.uses(&[]);
    let ours = server.call(PREPARE, prepare(&server, "worktree")).await;
    ensure!(ours["value"]["isOnPullRequestHead"] == true, "{ours}");
    ensure!(server.sh(&state)? == "Later\n## topic...origin/topic\n");
    ensure!(set_up() == 2);

    // And nothing is said about one of theirs that is up to date.
    beside.uses(&[path]);
    let theirs = server.call(PREPARE, prepare(&server, "worktree")).await;
    ensure!(theirs["value"] == ours["value"], "{theirs}");
    ensure!(set_up() == 2);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_of_both_servers_is_switched_only_when_all_is_committed() -> Result<()> {
    let beside = Beside::default();
    let server = Server::with_github(&[&beside]).await?;
    propose(&server)?;
    let folder = format!("{}/linked", server.root);
    beside.uses(&[&folder]);
    // Also when the user has git not mention new files.
    server.sh("cd linked && git config status.showUntrackedFiles no && echo new > new")?;
    let refused = server.call(PREPARE, prepare(&server, "local")).await;
    let detail = refused["cause"][0]["error"]["detail"].as_str();
    ensure!(
        detail.is_some_and(|detail| detail.contains("files that are not committed")),
        "{refused}"
    );
    let state = "cd linked && git branch --show-current && git branch --list topic";
    ensure!(server.sh(state)? == "main\n");

    server.sh("cd linked && rm new")?;
    let done = server.call(PREPARE, prepare(&server, "local")).await;
    ensure!(done["value"]["isOnPullRequestHead"] == true, "{done}");
    ensure!(server.sh("git -C linked branch --show-current")? == "topic\n");
    Ok(())
}

/// A `gt` signed in to a Forgejo of our own, with one pull request.
const FORGEJO: &str = r#"git init -q app && git -C app commit -q --allow-empty -m a
git -C app remote add origin https://forgejo.example.test/acme/app.git
cat > "${PATH%%:*}/gt" <<'END'
#!/bin/sh
if [ "$1" = auth ]; then
  echo '[{"host":"https://forgejo.example.test","user":"octo","active":true}]'
  exit 0
fi
echo "HTTP/1.1 200" >&2
echo '{"number":3,"title":"More","html_url":"https://forgejo.example.test/acme/app/pulls/3","state":"open","merged":false,"head":{"ref":"topic","label":"topic","sha":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","repo":{"full_name":"acme/app"}},"base":{"ref":"main","label":"main","sha":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","repo":{"full_name":"acme/app"}}}'
END
chmod +x "${PATH%%:*}/gt""#;

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_can_be_started_from_a_forgejo_pull_request() -> Result<()> {
    let server = Server::new().await?;
    server.sh(FORGEJO)?;
    let cwd = format!("{}/app", server.root);
    let found = server
        .call(
            "git.resolvePullRequest",
            json!({ "cwd": cwd, "reference": "3" }),
        )
        .await;
    ensure!(found["value"]["pullRequest"]["title"] == "More", "{found}");
    Ok(())
}

/// The state `git.preparePullRequestThread` leaves in a worktree of a private
/// TanStack Source pull request: the branch follows the companion under a name
/// of its own. Upstream pushes it to the public remote.
#[tokio::test]
async fn a_private_pull_request_in_a_worktree_is_not_pushed_to_the_public_remote() -> Result<()> {
    let server = Server::with_github(&[]).await?;
    server.sh(
        r"git init -q --bare public.git && git init -q --bare private.git
git init -q app && cd app
echo a > a && git add -A && git commit -qm Start
git config url.../public.git.insteadOf https://source.tanstack.com/@acme/app.git
git config url.../private.git.insteadOf https://source.tanstack.com/@acme/app.private.git
git remote add origin https://source.tanstack.com/@acme/app.git
git remote add acme https://source.tanstack.com/@acme/app.private.git
git push -qu origin main && git remote set-head origin main
git switch -qc feature/8 && echo secret > b && git add -A && git commit -qm Private
git push -q acme feature/8 && git switch -q main && git branch -qD feature/8
git fetch -q acme
git branch -q --track t3code/pr-8/feature/8 acme/feature/8
git switch -q t3code/pr-8/feature/8 && echo more >> b",
    )?;
    server.project("app", "app", &json!([])).await?;
    let done = server
        .run(json!({
            "actionId": "a",
            "cwd": format!("{}/app", server.root),
            "action": "commit_push",
        }))
        .await;
    let public = server.sh("git -C public.git branch --list")?;
    let private = server.sh("git -C private.git branch --list")?;
    ensure!(
        !public.contains("feature/8"),
        "the public repository has {public:?} after {}",
        done["exit"]
    );
    ensure!(private.contains("t3code/pr-8/feature/8"), "{private}");
    Ok(())
}

/// A checkout of `forgejo.example.test:acme/app` with a new branch, and a `gt`
/// which lists a pull request once one was posted. It notes what it is asked.
const ON_FORGEJO: &str = r#"git init -q --bare app.git
printf '#!/bin/sh\nfor last; do :; done\nexec ${last%%%% *} "%s"\n' "$PWD/app.git" > app.ssh
cat > "$PATH/gt" <<'END'
#!/bin/sh
here=${0%/*}
if [ "$1" = auth ]; then
  echo '[{"host":"https://forgejo.example.test","user":"octo","active":true}]'
  exit 0
fi
echo "$*" >> "$here/gt-log"
echo "HTTP/1.1 200" >&2
pull='{"number":3,"title":"More","html_url":"https://forgejo.example.test/acme/app/pulls/3","state":"open","merged":false,"head":{"ref":"topic","label":"topic","sha":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","repo":{"full_name":"acme/app"}},"base":{"ref":"main","label":"main","sha":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","repo":{"full_name":"acme/app"}}}'
case "$*" in
  *POST*) touch "$here/opened"; echo "$pull" ;;
  *pulls*) if [ -f "$here/opened" ]; then echo "[$pull]"; else echo '[]'; fi ;;
  *) echo '{"default_branch":"main","full_name":"acme/app"}' ;;
esac
END
chmod +x app.ssh "$PATH/gt"
git init -q app && cd app
git config core.sshCommand "$PWD/../app.ssh"
git config ssh.variant simple
echo a > a && git add -A && git commit -qm Start
git remote add origin git@forgejo.example.test:acme/app.git
git push -qu origin main
git remote set-head origin main
git switch -qc topic && echo b >> a && git commit -qam More"#;

/// Found by T161: `ChangeRequests::pull_requests` names neither Forgejo nor
/// TanStack Source, though `BranchLookup` opens pull requests on both. The
/// branch is pushed and then no pull request is opened.
#[tokio::test]
async fn a_pull_request_is_opened_on_forgejo() -> Result<()> {
    let server = Server::with_github(&[]).await?;
    server.sh(ON_FORGEJO)?;
    server.project("app", "app", &json!([])).await?;
    let done = server
        .run(json!({
            "actionId": "a",
            "cwd": format!("{}/app", server.root),
            "action": "commit_push_pr",
        }))
        .await;
    let pushed = server.sh("git -C app.git branch --list topic")?;
    ensure!(
        done["exit"]["_tag"] == "Success",
        "pushed: {pushed:?}, then {}",
        done["exit"]
    );
    server.sh("grep -q POST \"$PATH/gt-log\"")?;
    Ok(())
}

/// The same on TanStack Source. Its host is turned off here, so that nothing
/// is asked of it: upstream says that, once it has pushed.
#[tokio::test]
async fn opening_a_pull_request_on_tanstack_source_gets_as_far_as_its_login() -> Result<()> {
    let server = Server::with_github(&[]).await?;
    server.set(&json!({ "sourceControlHosts": { "tanstack-source": {
        "hosts": { "source.tanstack.com": { "enabled": false } }
    } } }))?;
    let on = ON_FORGEJO.replace(
        "git@forgejo.example.test:acme/app.git",
        "https://source.tanstack.com/@acme/app.git",
    );
    // Pushed before the remote is TanStack Source's by name.
    let on = on.replace(
        "git push -qu origin main",
        "git remote set-url origin ../app.git && git push -qu origin main",
    );
    let on = format!(
        "{on}\ngit push -qu origin topic\ngit remote set-url origin https://source.tanstack.com/@acme/app.git"
    );
    server.sh(&on)?;
    server.project("app", "app", &json!([])).await?;
    let done = server
        .run(json!({
            "actionId": "a",
            "cwd": format!("{}/app", server.root),
            "action": "create_pr",
        }))
        .await;
    let said = done["exit"].to_string();
    ensure!(said.contains("is turned off in Settings"), "{said}");
    Ok(())
}

/// A request to open that was answered by nothing is not sent again, and the
/// next action finds what the first one opened.
#[tokio::test]
async fn a_forgejo_pull_request_whose_answer_was_lost_is_not_asked_for_twice() -> Result<()> {
    let server = Server::with_github(&[]).await?;
    // It opens the request and then fails.
    let posted = r#"*POST*) touch "$here/opened"; echo "$pull" ;;"#;
    let on = ON_FORGEJO.replace(posted, r#"*POST*) touch "$here/opened"; exit 1 ;;"#);
    ensure!(on != ON_FORGEJO, "the stand-in was not changed");
    server.sh(&on)?;
    server.project("app", "app", &json!([])).await?;
    let run = |action: &str| json!({"actionId": action, "cwd": format!("{}/app", server.root), "action": action});
    let lost = server.run(run("commit_push_pr")).await;
    ensure!(lost["exit"]["_tag"] == "Failure", "{}", lost["exit"]);
    server.sh("[ $(grep -c POST \"$PATH/gt-log\") = 1 ]")?;
    let again = server.run(run("create_pr")).await;
    ensure!(again["exit"]["_tag"] == "Success", "{}", again["exit"]);
    ensure!(
        again.to_string().contains("opened_existing"),
        "{}",
        again["exit"]
    );
    server.sh("[ $(grep -c POST \"$PATH/gt-log\") = 1 ]")?;
    Ok(())
}

/// The same repository; a new branch from the private one is pushed. git
/// is told to reach the host elsewhere, and `git remote -v` then no longer shows
/// that the remote is private.
#[tokio::test]
async fn a_branch_of_a_private_one_whose_address_git_rewrites() -> Result<()> {
    let server = Server::with_github(&[]).await?;
    server.sh(
        r"git init -q --bare public.git && git init -q --bare private.git
git init -q app && cd app
echo a > a && git add -A && git commit -qm Start
git config url.../public.git.insteadOf https://source.tanstack.com/@acme/app.git
git config url.../private.git.insteadOf https://source.tanstack.com/@acme/app.private.git
git remote add origin https://source.tanstack.com/@acme/app.git
git remote add acme https://source.tanstack.com/@acme/app.private.git
git push -qu origin main && git remote set-head origin main
git switch -qc feature/8 && echo secret > b && git add -A && git commit -qm Private
git push -q acme feature/8 && git fetch -q acme
git switch -q --no-track -c mine acme/feature/8 && git branch -qD feature/8",
    )?;
    server.project("app", "app", &json!([])).await?;
    let cwd = format!("{}/app", server.root);
    let run = json!({ "actionId": "a", "cwd": cwd, "action": "push" });
    let done = server.run(run).await;
    let public = server.sh("git -C public.git branch --list")?;
    ensure!(
        !public.contains("mine"),
        "public: {public:?}, {}",
        done["exit"]
    );
    Ok(())
}

/// The git menu's "commit to a new branch and push" from a private
/// branch is refused, says why, and keeps the commit.
#[tokio::test]
async fn a_feature_branch_from_a_private_one_is_refused() -> Result<()> {
    let server = Server::with_github(&[]).await?;
    server.sh(r"git init -q --bare public.git
git init -q app && cd app
git config http.proxy http://127.0.0.1:1
echo a > a && git add -A && git commit -qm Start
git remote add origin ../public.git
git remote add acme https://source.tanstack.com/@acme/app.private.git
git push -qu origin main && git remote set-head origin main
git switch -qc theirs && echo secret > b && git add -A && git commit -qm Private
git update-ref refs/remotes/acme/feature/8 theirs && echo more >> b")?;
    server.project("app", "app", &json!([])).await?;
    let done = server
        .run(json!({
            "actionId": "a",
            "cwd": format!("{}/app", server.root),
            "action": "commit_push",
            "featureBranch": true,
            "commitMessage": "More",
        }))
        .await;
    let public = server.sh("git -C public.git branch --list")?;
    let here = server.sh("cd app && git branch --show-current && git status --short")?;
    ensure!(public == "* main\n", "{public:?}, {done}");
    let said = done.to_string();
    ensure!(
        said.contains("work of the private repository acme/app.private"),
        "{here:?}: {said}"
    );
    Ok(())
}
