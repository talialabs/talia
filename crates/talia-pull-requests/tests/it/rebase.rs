//! Rebasing a stack with real git, against what upstream's rebase left of the
//! same repositories (`upstream/rebase.mjs`): the dates are fixed, so every
//! commit has the same name in both.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use talia_app::Want;
use talia_git::{GitDriver, GitSettings};
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_pull_requests::github::{
    AppConfig, GhProcess, GitHub, GitHubConfig, HostSettings, NoSettings,
};
use talia_pull_requests::{Listing, SignIn};
use talia_shell::ProjectShells;

use crate::fake::{Answer, Fake, Seen};
use crate::list::{Projects, project};
use crate::signin::Store;

const CASES: &str = include_str!("../upstream/rebase-cases.json");
const RECORDED: &str = include_str!("../upstream/expected/rebase.json");

/// For commands that make no commit.
const ANY_DATE: &str = "1767225600 +0000";

/// The repositories of one case and a server that acts on its stack.
struct Rebasing {
    /// The host, which answers for as long as this lives.
    fake: Fake,
    listing: Listing,
    /// What every open layer was at when it was read.
    layers: Vec<(u64, String, String)>,
    /// The stack as the host lists it.
    listed: Arc<Mutex<Vec<Value>>>,
    remote: PathBuf,
    dir: tempfile::TempDir,
}

/// Changes to what the fake host says of the stack.
#[derive(Clone, Copy, Default)]
struct Host {
    /// The branches of this layer are a fork's.
    fork: Option<u64>,
    /// The viewer may not push this layer's branch.
    closed: Option<u64>,
    draft: bool,
    /// The default branch, when it is not `main`.
    default: Option<&'static str>,
    login: Login,
}

/// Whom the server acts as.
#[derive(Clone, Copy, Default, PartialEq)]
enum Login {
    #[default]
    Variable,
    /// Settings choose another of `gh`'s logins for the repository.
    Chosen,
    /// Signed in to the app, which was not let into the repository.
    App,
}

struct Chosen;

impl HostSettings for Chosen {
    fn github(&self) -> (Value, Value) {
        let host = json!({ "account": "octo", "repositories": { "acme/app": "worker" } });
        (json!({ "hosts": { "github.com": host } }), Value::Null)
    }
}

/// Every login has a token of its own.
const GH: &str = r#"#!/bin/sh
case "$*" in
"auth token"*"--user worker"*) echo worker-token ;;
"auth token"*) echo octo-token ;;
"config get user"*) echo octo ;;
*) exit 1 ;;
esac
"#;

fn github_as(fake: &Fake, login: Login) -> GitHub {
    let mut env = fake.env();
    let settings: Arc<dyn HostSettings> = match login {
        Login::Variable => {
            env.push(("GH_TOKEN".into(), "token".into()));
            Arc::new(NoSettings)
        }
        Login::Chosen => Arc::new(Chosen),
        Login::App => Arc::new(Store::signed_in("app-token")),
    };
    let gh = fake.dir.path().join("gh");
    script(&gh, GH);
    let github = GitHub::new(GitHubConfig {
        gh: GhProcess {
            program: gh.into(),
            env,
            cwd: fake.dir.path().to_owned(),
        },
        clock: Arc::new(fake.clock.clone()),
        settings,
        endpoints: Arc::new(fake.endpoints()),
    });
    if login != Login::App {
        return github;
    }
    let base = fake.base.clone();
    github.with_app(AppConfig {
        client_id: "Iv-made-up".to_owned(),
        store: Arc::new(Store::default()),
        web: Arc::new(move |_| base.clone()),
    })
}

fn git(cwd: &Path, home: &Path, date: &str, args: &[&str]) -> String {
    let done = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_AUTHOR_DATE", date)
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .env("GIT_COMMITTER_DATE", date)
        .output()
        .unwrap();
    assert!(
        done.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&done.stderr)
    );
    String::from_utf8(done.stdout).unwrap().trim().to_owned()
}

fn script(file: &Path, text: &str) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
    fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
}

/// The git of the server: the bare repository stands for the host's address
/// wherever a command goes to the remote. Its environment is the fixed date and
/// a configuration that signs every commit with a program that fails, has a
/// push hook and sends every address of the host to SSH.
fn server_git(dir: &Path, date: &str) -> GitDriver {
    let at = dir.display();
    script(
        &dir.join("hooks/pre-push"),
        &format!("#!/bin/sh\necho ran >> '{at}/hook-ran'\n"),
    );
    // Notes what a command is given, then is git. What the file `mode` says
    // happens to the push of the middle one of three layers.
    script(
        &dir.join("git"),
        &format!(
            r#"#!/bin/sh
at='{at}'
mode=$(cat "$at/mode" 2>/dev/null)
hold() {{ echo "$$ $1" > "$at/holding"; mv "$at/holding" "$at/held"; exec sleep 600; }}
env | grep -q eC1hY2Nlc3MtdG9rZW46 && echo "$*" >> "$at/with-token"
case " $* " in
*' push '* | *' fetch '* | *' ls-remote '*)
  env | grep ^GIT_CONFIG_ >> "$at/given"
  for word; do
    shift
    [ "$word" != origin ] || word="file://$at/remote.git"
    set -- "$@" "$word"
  done ;;
*' --write-tree '* | *' --remerge-diff '*) [ "$mode" != old ] || exit 129 ;;
*' checkout '*)
  {{ stat -c %a "$2" 2>/dev/null || stat -f %Lp "$2"; }} >> "$at/folders"
  echo "$GIT_LFS_SKIP_SMUDGE $(git -C "$2" config core.fsmonitor)" >> "$at/checked-out" ;;
esac
case " $* " in
*' push '*)
  echo "$GIT_CONFIG_KEY_0=$GIT_CONFIG_VALUE_0" >> "$at/pushes"
  case "$mode $*" in
  before*:refs/heads/feat/b) hold "$2" ;;
  after*:refs/heads/feat/b) git "$@"; hold "$2" ;;
  lost*:refs/heads/feat/b | silent*:refs/heads/feat/b) git "$@"; exit 1 ;;
  late*:refs/heads/feat/b) echo 'error: RPC failed; curl 56 Recv failure' >&2; exit 1 ;;
  raced*:refs/heads/feat/b) git --git-dir="$at/remote.git" update-ref refs/heads/feat/b refs/heads/feat/c ;;
  esac ;;
*' ls-remote '*) [ "$mode" != silent ] || exit 1 ;;
esac
exec git "$@"
"#
        ),
    );
    let config = dir.join("gitconfig");
    let written = format!(
        "[url \"git@github.com:\"]\n\tinsteadOf = https://github.com/\n\tpushInsteadOf = https://github.com/\n[commit]\n\tgpgsign = true\n[gpg]\n\tprogram = false\n[core]\n\thooksPath = {at}/hooks\n"
    );
    fs::write(&config, written).unwrap();
    let env: [(&str, OsString); 5] = [
        ("PATH", "/usr/bin:/bin".into()),
        ("HOME", dir.into()),
        ("GIT_CONFIG_GLOBAL", config.into()),
        ("GIT_CONFIG_NOSYSTEM", "1".into()),
        ("GIT_COMMITTER_DATE", date.into()),
    ];
    let env = env.into_iter().map(|(name, value)| (name.into(), value));
    let mut settings = GitSettings::new(env.collect());
    settings.program = dir.join("git");
    let uuids = Uuids::new(Arc::new(SystemRandom), Arc::new(SystemClock::new()));
    GitDriver::new(settings, Arc::new(uuids))
}

fn apply(work: &Path, home: &Path, date: &str, step: &Value) {
    let git = |args: &[&str]| git(work, home, date, args);
    let text = |key: &str| step[key].as_str().unwrap();
    if let Some(squashed) = step["squash"].as_str() {
        git(&["switch", "--quiet", "main"]);
        git(&["merge", "--quiet", "--squash", squashed]);
        git(&["commit", "--quiet", "-m", text("message")]);
        return;
    }
    if let Some(gone) = step["delete"].as_str() {
        let gone_there = format!(":refs/heads/{gone}");
        git(&["push", "--quiet", "origin", &gone_there]);
        git(&["branch", "--quiet", "-D", gone]);
        return;
    }
    match step["from"].as_str() {
        Some(from) => {
            git(&["switch", "--quiet", "-c", text("branch"), from]);
        }
        // The first commit is made on a branch that does not exist yet.
        None if git(&["symbolic-ref", "--short", "HEAD"]) != text("branch") => {
            git(&["switch", "--quiet", text("branch")]);
        }
        None => {}
    }
    if let Some(merged) = step["merge"].as_str() {
        git(&["merge", "--quiet", "--no-ff", "-m", text("message"), merged]);
        return;
    }
    fs::write(work.join(text("file")), text("text")).unwrap();
    git(&["add", "-A"]);
    let mut commit = vec!["commit", "--quiet", "-m", text("message")];
    commit.extend((step["amend"] == true).then_some("--amend"));
    git(&commit);
}

fn case(name: &str) -> (Value, Value, Value) {
    let spec: Value = serde_json::from_str(CASES).unwrap();
    let recorded: Value = serde_json::from_str(RECORDED).unwrap();
    let named = |all: &Value| {
        let mut all = all.as_array().unwrap().iter();
        all.find(|one| one["name"] == name).unwrap().clone()
    };
    (spec.clone(), named(&spec["cases"]), named(&recorded))
}

/// Builds the case's repositories as the recorder did and starts a host that
/// has them as one stack.
async fn rebasing(spec: &Value, case: &Value, host: Host) -> anyhow::Result<Rebasing> {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    let date = spec["date"].as_str().unwrap();
    let remote = home.join("remote.git");
    let work = home.join("work");
    let at = remote.to_str().unwrap();
    git(
        home,
        home,
        date,
        &["init", "--quiet", "--bare", "-b", "main", at],
    );
    git(home, home, date, &["init", "--quiet", "-b", "main", "work"]);
    git(&work, home, date, &["remote", "add", "origin", at]);
    let push = || {
        let all = "+refs/heads/*:refs/heads/*";
        git(&work, home, date, &["push", "--quiet", "origin", all]);
    };
    for step in case["build"].as_array().unwrap() {
        apply(&work, home, date, step);
    }
    push();
    let head = |branch: &str| git(&remote, home, date, &["rev-parse", branch]);
    let merged = case["merged"].as_str();
    let first = if merged.is_some() { 2 } else { 1 };
    let branches = case["layers"].as_array().unwrap().iter();
    let layers: Vec<(u64, String, String)> = (first..)
        .zip(branches)
        .map(|(number, branch)| {
            let branch = branch.as_str().unwrap();
            (number, branch.to_owned(), head(branch))
        })
        .collect();
    let mut listed: Vec<Value> = merged
        .map(|branch| {
            json!({ "number": 1, "state": "closed", "merged_at": "2026-01-01T00:00:00Z",
                "head": { "ref": branch, "sha": head(branch) } })
        })
        .into_iter()
        .collect();
    listed.extend(layers.iter().map(|(number, branch, sha)| {
        json!({ "number": number, "state": "open", "draft": host.draft,
            "head": { "ref": branch, "sha": sha } })
    }));
    if let Some(after) = case["after"].as_array() {
        for step in after {
            apply(&work, home, date, step);
        }
        push();
    }

    if let Some(refused) = case["refuses"].as_str() {
        script(
            &remote.join("hooks/update"),
            &format!("#!/bin/sh\n[ \"$1\" != refs/heads/{refused} ]\n"),
        );
        // The remote's own, not those of the server's configuration.
        let hooks = remote.join("hooks");
        let hooks = hooks.to_str().unwrap();
        git(&remote, home, date, &["config", "core.hooksPath", hooks]);
    }

    let fake = Fake::start().await?;
    let asked: Vec<u64> = layers.iter().map(|layer| layer.0).collect();
    let listed = Arc::new(Mutex::new(listed));
    let held = listed.clone();
    fake.server
        .handle(move |seen: &Seen| answers(seen, &held.lock().unwrap(), &asked, host));
    let github = github_as(&fake, host.login);
    let mut shell = serde_json::to_value(project("app", "Acme/App")?)?;
    shell["workspaceRoot"] = json!(work);
    let shells: Arc<dyn ProjectShells> = Arc::new(Projects(vec![serde_json::from_value(shell)?]));
    let rebased = spec["rebasedDate"].as_str().unwrap();
    let sign_in = Arc::new(SignIn::new(github.clone()));
    let listing = Listing::new(
        github,
        server_git(home, rebased),
        Want::ready(shells),
        Arc::new(fake.clock.clone()),
    )
    .with_sign_in(sign_in);
    Ok(Rebasing {
        fake,
        listing,
        layers,
        listed,
        remote,
        dir,
    })
}

fn answers(seen: &Seen, listed: &[Value], open: &[u64], host: Host) -> Option<Answer> {
    if seen.path.starts_with("/user/installations") {
        return Some(Answer::ok(&json!({ "installations": [] })));
    }
    if seen.path.contains("/stacks?") {
        return Some(Answer::ok(&json!([{
            "number": 3,
            "url": "https://api.github.com/repos/Acme/App/stacks/3",
            "base": { "ref": "main" },
            "pull_requests": listed,
        }])));
    }
    let query = seen.body["query"].as_str()?;
    if query.starts_with("query PullRequestBranchAccess") {
        let layer = |number: u64| {
            let name = match host.fork == Some(number) {
                true => "Someone/App",
                false => "Acme/App",
            };
            let permission = match host.closed == Some(number) {
                true => "READ",
                false => "WRITE",
            };
            let default = host.default.unwrap_or("main");
            json!({ "defaultBranchRef": { "name": default }, "pullRequest": {
                "maintainerCanModify": false,
                "headRepository": { "nameWithOwner": name, "viewerPermission": permission },
            }})
        };
        let data: serde_json::Map<String, Value> = open
            .iter()
            .enumerate()
            .map(|(index, number)| (format!("layer{index}"), layer(*number)))
            .collect();
        return Some(Answer::ok(&json!({ "data": data })));
    }
    Some(Answer::ok(&json!({ "data": { "repository": {
        "viewerPermission": "WRITE",
        "autoMergeAllowed": true,
        "pullRequest": {
            "id": "PR",
            "viewerCanUpdate": true,
            "headRepository": { "viewerPermission": "WRITE" },
        },
    }}})))
}

impl Rebasing {
    /// What the web app sends from the top layer.
    async fn act(&self) -> Result<String, Value> {
        let heads: Vec<Value> = self
            .layers
            .iter()
            .map(|(number, _, sha)| json!({ "number": number, "headSha": sha }))
            .collect();
        let input = json!({
            "projectId": "app",
            "host": "github.com",
            "repository": "Acme/App",
            "number": self.layers.last().unwrap().0,
            "action": "update-branch",
            "updateMethod": "rebase",
            "stackNumber": 3,
            "expectedStackHeads": heads,
        });
        self.listing.act("runAction", &input).await
    }

    fn heads(&self, of: &Value) -> Value {
        let home = self.dir.path();
        let heads = of.as_object().unwrap().keys().map(|branch| {
            let name = format!("refs/heads/{branch}");
            let asked = ["for-each-ref", "--format=%(objectname)", &name];
            let head = git(&self.remote, home, ANY_DATE, &asked);
            (branch.clone(), json!(head))
        });
        Value::Object(heads.collect())
    }

    /// The branches of the layers that are not where they were read.
    fn elsewhere(&self, now: &Value) -> Vec<u64> {
        let moved = self.layers.iter().filter(|(_, at, head)| now[at] != **head);
        moved.map(|(number, ..)| *number).collect()
    }

    /// The host lists the stack as it is by now, and answers it as layers.
    fn listed_now(&self) -> Vec<(u64, String, String)> {
        let home = self.dir.path();
        let mut now = self.layers.clone();
        let mut listed = self.listed.lock().unwrap();
        for ((_, branch, head), listed) in now.iter_mut().zip(listed.iter_mut()) {
            *head = git(&self.remote, home, ANY_DATE, &["rev-parse", branch]);
            listed["head"]["sha"] = json!(head);
        }
        now
    }

    /// Adds to the configuration of the person the server runs as.
    fn configure(&self, text: &str) {
        let file = self.dir.path().join("gitconfig");
        let held = fs::read_to_string(&file).unwrap();
        fs::write(file, format!("{held}{text}")).unwrap();
    }

    fn mode(&self, mode: &str) {
        fs::write(self.dir.path().join("mode"), mode).unwrap();
    }

    /// Waits until the git of the middle layer's push stands still, and answers
    /// its process id and the folder the stack is rebased in.
    async fn held(&self) -> (String, PathBuf) {
        loop {
            if let Some((pid, folder)) = self.noted("held").trim().split_once(' ') {
                return (pid.to_owned(), folder.into());
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// Everything of the person's own checkouts: branches, worktrees, what is
    /// staged, changed or new in them.
    fn checkouts(&self) -> Vec<String> {
        let home = self.dir.path();
        let git = |at: &str, args: &[&str]| git(&home.join(at), home, ANY_DATE, args);
        let mut seen = vec![
            git("work", &["for-each-ref"]),
            git("work", &["worktree", "list", "--porcelain"]),
        ];
        for at in ["work", "layer"] {
            seen.push(git(at, &["status", "--porcelain=v2", "--branch"]));
            seen.push(git(at, &["diff", "HEAD"]));
            seen.push(git(at, &["stash", "list"]));
        }
        seen.push(self.noted("layer/new.md"));
        seen
    }

    fn noted(&self, file: &str) -> String {
        fs::read_to_string(self.dir.path().join(file)).unwrap_or_default()
    }
}

const CHANGED: &str = "Its branch was changed by someone else meanwhile and was not overwritten.";

/// Upstream's words, and after them which branches moved, by where the recorded
/// rebase left them.
fn said(at: &Rebasing, wanted: &Value) -> Option<String> {
    let result = &wanted["result"];
    let mut said = result["message"].as_str()?.to_owned();
    let (stopped, done) = (&result["number"], result["completed"].as_u64().unwrap());
    let elsewhere = at.elsewhere(&wanted["heads"]);
    if said.contains("while pushing") && elsewhere.iter().any(|number| stopped == *number) {
        said = format!("{said} {CHANGED}");
    }
    let pushed = elsewhere.iter().filter(|number| **number <= done);
    let pushed: Vec<String> = pushed.map(|number| format!("#{number}")).collect();
    Some(match (done, pushed.is_empty()) {
        (0, _) => said,
        (_, true) => format!("{said} No branch was moved."),
        (_, false) => format!("{said} Pushed: {}.", pushed.join(", ")),
    })
}

#[tokio::test]
async fn a_stack_is_left_as_upstream_s_rebase_leaves_it() -> anyhow::Result<()> {
    let recorded: Value = serde_json::from_str(RECORDED)?;
    for wanted in recorded.as_array().unwrap() {
        let name = wanted["name"].as_str().unwrap();
        let (spec, case, wanted) = case(name);
        let at = rebasing(&spec, &case, Host::default()).await?;
        let done = at.act().await;
        match said(&at, &wanted) {
            None => assert!(done.is_ok(), "{name}: {done:?}"),
            Some(said) => {
                assert_eq!(done.expect_err(name)["detail"], said, "{name}");
            }
        }
        assert_eq!(at.heads(&wanted["heads"]), wanted["heads"], "{name}");
        // Nothing of the person's configuration runs in the clone.
        assert_eq!(at.noted("hook-ran"), "", "{name}");
    }
    Ok(())
}

#[tokio::test]
async fn the_token_goes_in_a_header_for_the_repository_alone() -> anyhow::Result<()> {
    let (spec, case, _) = case("each layer's own commits move onto the rebased layer below");
    let at = rebasing(&spec, &case, Host::default()).await?;
    at.act().await.expect("it is rebased");
    // `x-access-token:token`
    let line = "http.https://github.com/Acme/App.git.extraheader=AUTHORIZATION: basic eC1hY2Nlc3MtdG9rZW46dG9rZW4=";
    assert_eq!(at.noted("pushes"), format!("{line}\n{line}\n"));
    Ok(())
}

#[tokio::test]
async fn a_stack_with_a_branch_the_viewer_cannot_push_is_not_touched() -> anyhow::Result<()> {
    let (spec, case, _) = case("each layer's own commits move onto the rebased layer below");
    let refused = "You cannot update every branch in this stack. Check write access and fork maintainer permissions before retrying.";
    for host in [
        Host {
            closed: Some(1),
            ..Host::default()
        },
        Host {
            fork: Some(2),
            ..Host::default()
        },
    ] {
        let at = rebasing(&spec, &case, host).await?;
        let failed = at.act().await.expect_err("refused");
        assert_eq!(failed["detail"], refused);
        assert_eq!(at.noted("pushes"), "");
    }
    Ok(())
}

#[tokio::test]
async fn drafts_are_rebased_with_the_rest() -> anyhow::Result<()> {
    let (spec, case, wanted) = case("each layer's own commits move onto the rebased layer below");
    let draft = Host {
        draft: true,
        ..Host::default()
    };
    let at = rebasing(&spec, &case, draft).await?;
    at.act().await.expect("it is rebased");
    assert_eq!(at.heads(&wanted["heads"]), wanted["heads"]);
    Ok(())
}

const THREE: &str = "three layers move one after the other";

#[tokio::test]
async fn the_person_s_own_branches_and_worktrees_stay_as_they_are() -> anyhow::Result<()> {
    for name in [THREE, "the middle layer conflicts"] {
        let (spec, case, wanted) = case(name);
        let at = rebasing(&spec, &case, Host::default()).await?;
        let home = at.dir.path();
        let (work, layer) = (home.join("work"), home.join("layer"));
        let git = |cwd: &Path, args: &[&str]| git(cwd, home, ANY_DATE, args);
        git(&work, &["worktree", "add", "--quiet", "../layer", "feat/b"]);
        fs::write(layer.join("b.md"), "not committed\n")?;
        fs::write(layer.join("staged.md"), "staged\n")?;
        git(&layer, &["add", "staged.md"]);
        fs::write(layer.join("new.md"), "new\n")?;
        let before = at.checkouts();
        assert_eq!(at.act().await.is_ok(), name == THREE);
        assert_eq!(at.heads(&wanted["heads"]), wanted["heads"], "{name}");
        assert_eq!(at.checkouts(), before, "{name}");
    }
    Ok(())
}

/// The server ends while the middle of three layers is pushed, before the push
/// or right after it arrived. Nothing is lost, and asked again it goes on to
/// what an undisturbed rebase leaves.
#[tokio::test]
async fn a_rebase_the_server_stopped_in_goes_on_when_it_is_asked_again() -> anyhow::Result<()> {
    let (spec, case, wanted) = case(THREE);
    for (mode, moved) in [("before", vec![1]), ("after", vec![1, 2])] {
        let mut at = rebasing(&spec, &case, Host::default()).await?;
        at.mode(mode);
        let (pid, folder) = tokio::select! {
            done = at.act() => panic!("{mode}: it did not stand still: {done:?}"),
            held = at.held() => held,
        };
        let now = at.heads(&wanted["heads"]);
        assert_eq!(at.elsewhere(&now), moved, "{mode}");
        for (_, branch, _) in at.layers.iter().filter(|layer| moved.contains(&layer.0)) {
            assert_eq!(now[branch], wanted["heads"][branch], "{mode}");
        }
        assert!(!folder.exists(), "{mode}: the folder of the rebase is gone");
        let process = Path::new("/proc").join(pid).join("cmdline");
        while fs::read(&process).is_ok_and(|line| !line.is_empty()) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }

        at.mode("");
        // What the person saw no longer holds, and nothing is written on it.
        let layers = at.listed_now();
        let failed = at.act().await.expect_err("the stack moved");
        assert_eq!(
            failed["detail"],
            "The stack changed. Refresh it before trying again."
        );
        assert_eq!(at.heads(&wanted["heads"]), now, "{mode}");
        at.layers = layers;
        at.act().await.expect("it goes on");
        assert_eq!(at.heads(&wanted["heads"]), wanted["heads"], "{mode}");
    }
    Ok(())
}

#[tokio::test]
async fn a_push_whose_answer_was_lost_is_looked_up() -> anyhow::Result<()> {
    let (spec, case, wanted) = case(THREE);
    let at = rebasing(&spec, &case, Host::default()).await?;
    at.mode("lost");
    at.act().await.expect("the push had arrived");
    assert_eq!(at.heads(&wanted["heads"]), wanted["heads"]);

    let at = rebasing(&spec, &case, Host::default()).await?;
    at.mode("silent");
    let failed = at.act().await.expect_err("nobody can tell");
    assert_eq!(
        failed["detail"],
        "Stack rebase stopped at PR #2 while pushing. 1 layers were rebased. Whether that push arrived is not known; look at its branch on GitHub. Pushed: #1."
    );
    Ok(())
}

/// The branch changes after it was fetched, right before it is pushed.
#[tokio::test]
async fn a_push_that_comes_first_is_kept() -> anyhow::Result<()> {
    let (spec, case, wanted) = case(THREE);
    let at = rebasing(&spec, &case, Host::default()).await?;
    at.mode("raced");
    let failed = at.act().await.expect_err("refused");
    assert_eq!(
        failed["detail"],
        format!(
            "Stack rebase stopped at PR #2 while pushing. 1 layers were rebased. {CHANGED} Pushed: #1."
        )
    );
    let theirs = &at.layers[2].2;
    let now = at.heads(&wanted["heads"]);
    assert_eq!(
        (&now["feat/b"], &now["feat/c"]),
        (&json!(theirs), &json!(theirs))
    );
    Ok(())
}

/// The server's own folder for a stack holds the code of a repository that may
/// be private.
#[tokio::test]
async fn nobody_else_can_read_the_folder_and_an_old_one_is_removed() -> anyhow::Result<()> {
    let (spec, case, _) = case(THREE);
    let at = rebasing(&spec, &case, Host::default()).await?;
    // Of a server that was killed long before the test's clock began.
    let left = tempfile::Builder::new()
        .prefix("talia-stack-rebase-")
        .tempdir()?;
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    fs::File::open(left.path())?.set_modified(old)?;
    at.act().await.expect("it is rebased");
    assert_eq!(at.noted("folders"), "700\n700\n700\n");
    assert!(!left.path().exists());
    Ok(())
}

/// What is checked is checked as the login that then pushes.
#[tokio::test]
async fn the_checks_and_the_push_are_one_login_s() -> anyhow::Result<()> {
    let (spec, case, _) = case(THREE);
    for (login, token) in [(Login::Chosen, "worker-token"), (Login::App, "octo-token")] {
        let host = Host {
            login,
            ..Host::default()
        };
        let at = rebasing(&spec, &case, host).await?;
        at.act().await.expect("it is rebased");
        let seen = at.fake.server.take_seen();
        let asked = seen
            .iter()
            .filter(|seen| !seen.path.starts_with("/user/installations"));
        let asked: BTreeSet<_> = asked.map(|seen| seen.header("authorization")).collect();
        let bearer = format!("Bearer {token}");
        assert_eq!(asked, BTreeSet::from([Some(bearer.as_str())]));
        let basic = STANDARD.encode(format!("x-access-token:{token}"));
        let pushes = at.noted("pushes");
        assert_eq!(pushes.lines().count(), 3);
        assert!(pushes.lines().all(|line| line.ends_with(&basic)), "{token}");
    }
    Ok(())
}

/// A layer that needed no push lies below one whose push nobody can tell of.
#[tokio::test]
async fn nothing_is_said_of_a_push_that_may_have_arrived() -> anyhow::Result<()> {
    let (spec, case, _) = case("a lower layer that got more commits");
    // The answer and the look-up are lost, or the push is not there yet.
    for mode in ["silent", "late"] {
        let at = rebasing(&spec, &case, Host::default()).await?;
        at.mode(mode);
        let failed = at.act().await.expect_err("nobody can tell");
        assert_eq!(
            failed["detail"],
            "Stack rebase stopped at PR #2 while pushing. 1 layers were rebased. Whether that push arrived is not known; look at its branch on GitHub.",
            "{mode}"
        );
    }
    Ok(())
}

/// A program the person's configuration names by a relative path is the
/// branch's own file.
#[tokio::test]
async fn only_what_goes_to_the_remote_is_given_the_token() -> anyhow::Result<()> {
    let driver = "#!/bin/sh\nenv >> \"$HOME/driver-ran\"\ngit merge-file \"$2\" \"$1\" \"$3\"\n";
    let build = json!([
        { "branch": "main", "file": "index.ts", "text": "1\n2\n3\n4\n5\n", "message": "Initial" },
        { "branch": "main", "file": ".gitattributes", "text": "*.ts merge=ours\n", "message": "Merges" },
        { "branch": "main", "file": "driver", "text": driver, "message": "Driver" },
        { "branch": "feat/a", "from": "main", "file": "index.ts", "text": "1\n2\n3\n4\nfive\n", "message": "A" },
        { "branch": "main", "file": "index.ts", "text": "one\n2\n3\n4\n5\n", "message": "One" },
    ]);
    let at = built(build, &["feat/a"]).await?;
    at.configure("[merge \"ours\"]\n\tdriver = sh ./driver %O %A %B\n");
    at.configure("[core]\n\tfsmonitor = ./driver\n");
    at.act().await.expect("it is rebased");
    let ran = at.noted("driver-ran");
    assert!(ran.contains("GIT_CONFIG_COUNT"), "the driver ran");
    let secret = STANDARD.encode("x-access-token:token");
    assert!(!ran.contains(&secret));
    let given = at.noted("with-token");
    let sent: Vec<bool> = given
        .lines()
        .map(|line| line.contains(" fetch ") || line.contains(" push "))
        .collect();
    assert_eq!(sent, [true, true], "{given}");
    assert_eq!(at.noted("checked-out"), "1 false\n");
    Ok(())
}

/// The stack `layers` of a history made for one test.
async fn built(build: Value, layers: &[&str]) -> anyhow::Result<Rebasing> {
    let (spec, ..) = case(THREE);
    let case = json!({ "build": build, "layers": layers });
    rebasing(&spec, &case, Host::default()).await
}

fn would_lose(number: u64, rebased: u64) -> String {
    format!(
        "Rebasing PR #{number} would lose or undo changes it holds, so it was not pushed. {rebased} layers were rebased; rebase #{number} yourself and look at the result before you push."
    )
}

/// Git leaves out a commit that brings again what one of the layer below
/// brought and took back, once that layer was moved.
#[tokio::test]
async fn a_change_that_was_taken_back_and_made_again_is_not_lost() -> anyhow::Result<()> {
    let commit = |branch: &str, file: &str, text: &str| json!({ "branch": branch, "file": file, "text": text, "message": format!("{file} {text}") });
    let from = |from: &str, mut step: Value| {
        step["from"] = json!(from);
        step
    };
    // In the second history both layers change one line, so what they come to
    // cannot be merged and compared.
    for (one, two) in [("1\na\n", "1\na\nb\n"), ("2\n", "3\n")] {
        let build = json!([
            commit("main", "x.md", "old\n"),
            commit("main", "line.md", "1\n"),
            from("main", commit("feat/a", "x.md", "new\n")),
            commit("feat/a", "x.md", "old\n"),
            commit("feat/a", "line.md", one),
            from("feat/a", commit("feat/b", "x.md", "new\n")),
            commit("feat/b", "line.md", two),
            commit("main", "README.md", "ahead\n"),
        ]);
        for mode in ["", "old"] {
            let mut at = built(build.clone(), &["feat/a", "feat/b"]).await?;
            at.mode("late");
            at.act().await.expect_err("it stops at the upper layer");
            let layers = at.listed_now();
            assert_ne!(layers[0].2, at.layers[0].2, "the lower one moved");
            at.layers = layers;
            let before = at.heads(&json!({ "main": 0, "feat/a": 0, "feat/b": 0 }));

            at.mode(mode);
            let failed = at.act().await.expect_err("a commit would be left out");
            assert_eq!(
                failed["detail"],
                format!("{} No branch was moved.", would_lose(2, 1)),
                "{one} {mode}"
            );
            assert_eq!(at.heads(&before), before);
        }
    }
    Ok(())
}

/// `git rebase` leaves merge commits out, and with them what was changed while
/// merging.
#[tokio::test]
async fn a_change_made_in_a_merge_commit_is_not_lost() -> anyhow::Result<()> {
    let history = |own: bool, taken: bool| {
        let mut build = vec![
            json!({ "branch": "main", "file": "a.md", "text": "1\n", "message": "Initial" }),
            json!({ "branch": "feat/a", "from": "main", "file": "a.md", "text": "2\n", "message": "A" }),
            json!({ "branch": "main", "file": "README.md", "text": "ahead\n", "message": "Docs" }),
            json!({ "branch": "feat/a", "merge": "main", "message": "Merge main" }),
        ];
        if own {
            build.push(json!({ "branch": "feat/a", "file": "own.md", "text": "own\n", "message": "Merge main", "amend": true }));
        }
        build.push(json!({ "branch": "feat/a", "file": "a.md", "text": "3\n", "message": "A2" }));
        build.push(
            json!({ "branch": "main", "file": "later.md", "text": "later\n", "message": "Later" }),
        );
        if taken {
            build.push(
                json!({ "branch": "main", "file": "a.md", "text": "2\n", "message": "A, taken" }),
            );
        }
        json!(build)
    };
    // With A in the base as well the whole does not merge, though each commit
    // applies.
    for taken in [false, true] {
        for mode in ["", "old"] {
            let at = built(history(true, taken), &["feat/a"]).await?;
            at.mode(mode);
            let failed = at.act().await.expect_err("own.md would be lost");
            assert_eq!(failed["detail"], would_lose(1, 0), "{taken} {mode}");
            assert_eq!(at.noted("pushes"), "");

            let at = built(history(false, taken), &["feat/a"]).await?;
            at.mode(mode);
            at.act().await.expect("nothing is lost");
            let git = |args: &[&str]| git(&at.remote, at.dir.path(), ANY_DATE, args);
            assert_eq!(git(&["show", "feat/a:a.md"]), "3");
            let below = git(&["merge-base", "main", "feat/a"]);
            assert_eq!(below, git(&["rev-parse", "main"]));
        }
    }
    Ok(())
}

/// Every test here runs with a configuration that sends the host's addresses
/// to SSH, which is switched off. These cannot be.
#[tokio::test]
async fn a_configuration_that_sends_the_push_elsewhere_is_refused() -> anyhow::Result<()> {
    let (spec, case, _) = case(THREE);
    let whole = "https://github.com/Acme/App.git";
    let other = "https://example.com/other.git";
    for elsewhere in [
        format!("[remote \"origin\"]\n\tpushurl = {other}\n"),
        format!("[remote \"origin\"]\n\turl = {other}\n"),
        format!("[url \"git@github.com:Acme/App\"]\n\tinsteadOf = {whole}\n"),
        format!("[url \"{other}\"]\n\tpushInsteadOf = {whole}\n"),
    ] {
        let at = rebasing(&spec, &case, Host::default()).await?;
        at.configure(&elsewhere);
        let failed = at.act().await.expect_err("refused");
        assert_eq!(
            failed["detail"],
            "Git's configuration on talia's machine sends https://github.com/Acme/App.git to another address, so the stack was not rebased. Look for `insteadOf`, `pushInsteadOf` and `remote.origin` in `git config --global --list`.",
            "{elsewhere}"
        );
        assert_eq!(at.noted("given"), "", "{elsewhere}");
    }
    Ok(())
}

#[tokio::test]
async fn the_default_branch_and_the_base_are_no_layers() -> anyhow::Result<()> {
    let (spec, mut case, _) = case(THREE);
    let refused = |number: u64, branch: &str| {
        format!(
            "PR #{number} is from `{branch}`, which other work is based on. Rebasing the stack would overwrite that branch, so nothing was changed."
        )
    };
    let default = |default| Host {
        default: Some(default),
        ..Host::default()
    };
    let at = rebasing(&spec, &case, default("feat/b")).await?;
    let failed = at.act().await.expect_err("refused");
    assert_eq!(failed["detail"], refused(2, "feat/b"));
    assert_eq!(at.noted("given"), "");

    case["layers"] = json!(["main", "feat/a"]);
    let at = rebasing(&spec, &case, default("trunk")).await?;
    let failed = at.act().await.expect_err("refused");
    assert_eq!(failed["detail"], refused(1, "main"));
    assert_eq!(at.noted("given"), "");
    Ok(())
}

/// Git 2.54 runs the hooks its configuration defines, and some of it may hold
/// for this remote alone.
#[tokio::test]
async fn hooks_configured_for_the_remote_are_switched_off() -> anyhow::Result<()> {
    let (spec, case, _) = case(THREE);
    let at = rebasing(&spec, &case, Host::default()).await?;
    let own = at.dir.path().join("own");
    let hook = "[hook \"scan\"]\n\tcommand = scan\n\tevent = pre-push\n";
    fs::write(&own, hook)?;
    at.configure(&format!(
        "[includeIf \"hasconfig:remote.*.url:https://github.com/**\"]\n\tpath = {}\n",
        own.display()
    ));
    at.act().await.expect("it is rebased");
    assert!(at.noted("given").contains("=hook.scan.enabled\n"));
    Ok(())
}
