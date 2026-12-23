//! Rebasing a stack with real git, against what upstream's rebase left of the
//! same repositories (`upstream/rebase.mjs`): the dates are fixed, so every
//! commit has the same name in both.

use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::Want;
use talia_git::{GitDriver, GitSettings};
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_pull_requests::Listing;
use talia_shell::ProjectShells;

use crate::fake::{Answer, Fake, Seen};
use crate::list::{Projects, project};

const CASES: &str = include_str!("../upstream/rebase-cases.json");
const RECORDED: &str = include_str!("../upstream/expected/rebase.json");

/// The repositories of one case and a server that acts on its stack.
struct Rebasing {
    /// The host, which answers for as long as this lives.
    _fake: Fake,
    listing: Listing,
    /// What every open layer was at when it was read.
    layers: Vec<(u64, String, String)>,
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

/// The git of the server: its environment is the fixed date and a
/// configuration that sends the host's address to the bare repository, signs
/// every commit with a program that fails and has a push hook.
fn server_git(dir: &Path, remote: &Path, date: &str) -> GitDriver {
    let at = dir.display();
    script(
        &dir.join("hooks/pre-push"),
        &format!("#!/bin/sh\necho ran >> '{at}/hook-ran'\n"),
    );
    // Notes what a push is given, then is git.
    script(
        &dir.join("git"),
        &format!(
            "#!/bin/sh\ncase \" $* \" in *' push '*) echo \"$GIT_CONFIG_KEY_0=$GIT_CONFIG_VALUE_0\" >> '{at}/pushes';; esac\nexec git \"$@\"\n"
        ),
    );
    let config = dir.join("gitconfig");
    let written = format!(
        "[url \"file://{}\"]\n\tinsteadOf = https://github.com/Acme/App.git\n[commit]\n\tgpgsign = true\n[gpg]\n\tprogram = false\n[core]\n\thooksPath = {at}/hooks\n",
        remote.display()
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
    fs::write(work.join(text("file")), text("text")).unwrap();
    git(&["add", "-A"]);
    git(&["commit", "--quiet", "-m", text("message")]);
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
        let all = "refs/heads/*:refs/heads/*";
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

    let fake = Fake::start().await?;
    let asked: Vec<u64> = layers.iter().map(|layer| layer.0).collect();
    fake.server
        .handle(move |seen: &Seen| answers(seen, &listed, &asked, host));
    let github =
        fake.github_with_env([fake.env(), vec![("GH_TOKEN".into(), "token".into())]].concat());
    let shells: Arc<dyn ProjectShells> = Arc::new(Projects(vec![project("app", "Acme/App")?]));
    let rebased = spec["rebasedDate"].as_str().unwrap();
    let listing = Listing::new(
        github,
        server_git(home, &remote, rebased),
        Want::ready(shells),
        Arc::new(fake.clock.clone()),
    );
    Ok(Rebasing {
        _fake: fake,
        listing,
        layers,
        remote,
        dir,
    })
}

fn answers(seen: &Seen, listed: &[Value], open: &[u64], host: Host) -> Option<Answer> {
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
            json!({ "pullRequest": {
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
            let head = git(&self.remote, home, "0 +0000", &["rev-parse", branch]);
            (branch.clone(), json!(head))
        });
        Value::Object(heads.collect())
    }

    fn noted(&self, file: &str) -> String {
        fs::read_to_string(self.dir.path().join(file)).unwrap_or_default()
    }
}

/// Upstream's words, and after them the layers that were done.
fn said(result: &Value) -> Option<String> {
    let message = result["message"].as_str()?;
    let done = result["completed"].as_u64().unwrap();
    let done: Vec<String> = (1..=done).map(|number| format!("#{number}")).collect();
    Some(match done.is_empty() {
        true => message.to_owned(),
        false => format!("{message} Rebased: {}.", done.join(", ")),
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
        match said(&wanted["result"]) {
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
