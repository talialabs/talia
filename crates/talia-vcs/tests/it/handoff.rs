//! A thread moved into a new worktree, against upstream's answers for the same
//! scripted repositories (`tests/upstream/handoff.sh`): what is said, what is
//! committed, and what is left in the folders afterwards.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use serde_json::{Value, json};
use talia_git::{Env, GitDriver, GitSettings, WorktreeSettings};
use talia_kernel::WorktreeHandoff;
use talia_model::{ProjectId, RunId, ThreadId};
use talia_prims::UuidSource;
use talia_vcs::{HandoffHost, HandoffProject, HandoffThread, Setup, handoff};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Default)]
struct Counter(AtomicU64);

impl UuidSource for Counter {
    fn v4(&self) -> String {
        format!("test-{}", self.0.fetch_add(1, Ordering::Relaxed))
    }

    fn v7(&self) -> String {
        self.v4()
    }
}

/// The recorder's stand-ins.
struct Stubs {
    root: PathBuf,
    case: Value,
    reads: AtomicUsize,
    command: Mutex<Value>,
    /// Cancelled at the look before the binding when the case says so.
    cancel: CancellationToken,
}

impl Stubs {
    fn full_access(&self) -> bool {
        self.case["runtimeMode"].is_null()
    }
}

#[async_trait]
impl HandoffHost for Stubs {
    async fn thread(&self, _: &ThreadId) -> Result<Option<HandoffThread>, String> {
        let mut change = self.case["thread"].clone();
        if self.reads.fetch_add(1, Ordering::Relaxed) > 0 && !self.case["meanwhile"].is_null() {
            change = self.case["meanwhile"].clone();
        }
        if self.case["cancelledAtTheEnd"] == true && self.reads.load(Ordering::Relaxed) > 1 {
            self.cancel.cancel();
        }
        Ok(Some(HandoffThread {
            project_id: talia_kernel::testing::id("project:handoff"),
            worktree_path: change["worktreePath"].as_str().map(str::to_owned),
            branch: None,
            archived: change["archived"] == true,
        }))
    }

    async fn project(&self, _: &ProjectId) -> Result<Option<HandoffProject>, String> {
        Ok(Some(HandoffProject {
            workspace_root: self.root.join("project").to_string_lossy().into_owned(),
        }))
    }

    async fn start_from_origin(&self, _: &ProjectId) -> bool {
        false
    }

    async fn worktree_settings(&self, _: &str) -> WorktreeSettings {
        WorktreeSettings {
            default_directory: self.root.join("t3/worktrees"),
            directory: String::new(),
            home: self.root.join("home"),
            submodules: None,
            refresh_index_before_returning: false,
            checkout_cache: None,
        }
    }

    async fn may_run_project_commands(&self, _: &ThreadId) -> bool {
        self.full_access()
    }

    async fn bind(
        &self,
        command: Value,
        _message_id: &str,
    ) -> Result<Option<&'static str>, String> {
        let follows = !command["continuation"].is_null();
        if let Some(line) = self.case["whileBinding"].as_str() {
            let worktree = command["worktreePath"].as_str().expect("a path");
            let ran = Command::new("sh")
                .args(["-c", line])
                .current_dir(worktree)
                .env_clear()
                .envs(environment(&self.root.join("home")))
                .status();
            assert!(ran.is_ok_and(|status| status.success()), "{line}");
        }
        *self.command.lock().expect("the lock") = command;
        match self.case["refuses"].as_str() {
            Some(reason) => Err(reason.to_owned()),
            None => Ok(follows.then_some("queued")),
        }
    }

    async fn threads_in(&self, _: &str) -> Result<Vec<String>, String> {
        let users = self.case["users"].as_array().into_iter().flatten();
        Ok(users.filter_map(Value::as_str).map(str::to_owned).collect())
    }

    async fn stop_reached(&self, _: &ThreadId, _: &RunId) -> Result<bool, String> {
        Ok(self.case["stopped"] == true)
    }

    async fn set_up(&self, _: &ThreadId, _: &ProjectId, _: &str) -> Setup {
        Setup::NoScript
    }

    fn refresh(&self, _: &str) {}
}

fn environment(home: &Path) -> Env {
    let mut env = Env::new();
    let config = home.join(".gitconfig");
    let path = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into());
    for (key, value) in [
        ("PATH", path.as_str()),
        ("HOME", &home.to_string_lossy()),
        ("GIT_CONFIG_GLOBAL", &config.to_string_lossy()),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z"),
        ("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z"),
        ("LANG", "C.UTF-8"),
        ("TZ", "UTC"),
    ] {
        env.insert(key.into(), value.into());
    }
    env
}

fn shell(lines: &[&Value], folder: &Path, env: &Env) -> Result<String> {
    let lines: Vec<&str> = lines
        .iter()
        .filter_map(|lines| lines.as_array())
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let ran = Command::new("sh")
        .args(["-c", &lines.join("\n")])
        .current_dir(folder)
        .env_clear()
        .envs(env)
        .output()?;
    Ok(String::from_utf8_lossy(&ran.stdout).into_owned())
}

/// The temporary folder and the part of a worktree's name that comes from it.
fn normal(value: &Value, root: &str) -> Value {
    let hashed = regex::Regex::new("wanted-[0-9a-f]{16}").expect("a pattern");
    let text = value.to_string().replace(root, "{root}");
    let text = hashed.replace_all(&text, "wanted-{hash}");
    serde_json::from_str(&text).expect("JSON")
}

async fn run(all: &Value, case: &Value) -> Result<(Value, String)> {
    let directory = tempfile::tempdir()?;
    let root = directory.path().canonicalize()?;
    let (home, project) = (root.join("home"), root.join("project"));
    std::fs::create_dir(&home)?;
    std::fs::create_dir(&project)?;
    let identity =
        "[user]\n\tname = Parity\n\temail = parity@localhost\n[init]\n\tdefaultBranch = main\n";
    std::fs::write(home.join(".gitconfig"), identity)?;
    let env = environment(&home);
    let setup = [&json!(["set -e"]), &all["prelude"], &case["setup"]];
    shell(&setup, &project, &env)?;

    let git = GitDriver::new(GitSettings::new(env.clone()), Arc::new(Counter::default()));
    let host = Stubs {
        root: root.clone(),
        case: case.clone(),
        reads: AtomicUsize::new(0),
        command: Mutex::new(Value::Null),
        cancel: CancellationToken::new(),
    };
    let input = &case["input"];
    let text = |key: &str| input[key].as_str().map(str::to_owned);
    let part = |kind: &str, operation: &str| {
        format!("{kind}:mcp:session%3A1:{operation}:00000000-0000-4000-8000-000000000000")
    };
    let request = WorktreeHandoff {
        thread_id: talia_kernel::testing::id("thread:handoff"),
        command_id: part("command", "worktree-handoff"),
        message_id: part("message", "worktree-continuation"),
        branch: text("branch").unwrap_or_default(),
        base_ref: text("baseRef"),
        start_from_origin: input["startFromOrigin"].as_bool(),
        run_setup_script: true,
        continuation_prompt: text("continuationPrompt"),
        resume_run_id: case["run"].as_str().map(talia_kernel::testing::id),
    };
    if case["cancelledInASubmodule"] == true {
        // The setup's hook says on a pipe that the submodule is checked out.
        let (pipe, cancel) = (root.join("at"), host.cancel.clone());
        std::thread::spawn(move || {
            let _ = std::fs::read(pipe);
            cancel.cancel();
        });
    }
    let answer = match handoff(&host, &git, &request, &host.cancel).await {
        Ok(value) => json!({ "ok": value }),
        Err(error) => json!({ "error": { "code": error.code, "message": error.message } }),
    };
    let after = shell(&[&all["snapshot"]], &project, &env)?;
    let command = host.command.into_inner().expect("the lock");
    let root = root.to_string_lossy().into_owned();
    let found = json!({ "answer": answer, "command": command, "after": after });
    Ok((normal(&found, &root), root))
}

#[tokio::test]
async fn a_handoff_answers_and_leaves_what_upstream_does() -> Result<()> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream");
    let read = |name: &str| -> Result<Value> {
        Ok(serde_json::from_slice(&std::fs::read(folder.join(name))?)?)
    };
    let all = read("handoff.json")?;
    let expected = read("handoff.expected.json")?;
    let mut wrong = Vec::new();
    for case in all["cases"].as_array().expect("cases") {
        let name = case["name"].as_str().expect("a name");
        let (found, root) = run(&all, case).await?;
        let theirs = normal(&expected[name], &root);
        for part in ["answer", "command", "after"] {
            if found[part] != theirs[part] {
                wrong.push(format!(
                    "{name}, {part}:\n  ours     {}\n  upstream {}",
                    found[part], theirs[part]
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

fn prelude() -> Value {
    json!([
        "git init -q -b main",
        "printf 'one\\n' > a.txt",
        "git add a.txt",
        "git commit -qm one"
    ])
}

/// The branches, and how many worktrees there are.
fn left() -> Value {
    json!([
        "git for-each-ref refs/heads --format='%(refname:short)'",
        "git worktree list --porcelain | grep -c '^worktree '"
    ])
}

/// A submodule whose checkout in a new worktree says so on a pipe and then takes
/// a while: the worktree is there, and can be cancelled.
fn submodule() -> Value {
    json!([
        "git config --global protocol.file.allow always",
        "git init -q -b main ../lib && git -C ../lib commit -q --allow-empty -m lib",
        "git submodule --quiet add \"$(cd ../lib && pwd)\" sub && git commit -qm sub",
        "mkdir ../hooks && mkfifo ../at",
        "printf '#!/bin/sh\\ncase \"$PWD\" in */worktrees/*/sub) echo > %s; exec sleep 5;; esac\\n' \"$(cd .. && pwd)/at\" > ../hooks/post-checkout",
        "chmod +x ../hooks/post-checkout",
        "git config --global core.hooksPath \"$(cd .. && pwd)/hooks\""
    ])
}

/// What a handoff that does not move the thread leaves, when `case` says how.
async fn ends(case: Value) -> Result<String> {
    let all = json!({ "prelude": prelude(), "snapshot": left() });
    let (found, _) = run(&all, &case).await?;
    assert!(found["answer"]["error"].is_object(), "{case}: {found}");
    Ok(found["after"].as_str().context("what is left")?.to_owned())
}

/// A worktree that is there is not git's to take back any more: the handoff
/// removes it, whether the cancel comes in its submodules or just before the
/// thread would be moved. A Stop that is only recorded stops the move too.
#[tokio::test]
async fn a_cancelled_handoff_takes_back_the_worktree_it_made() -> Result<()> {
    let input = json!({ "branch": "wanted" });
    let cases = [
        json!({ "cancelledInASubmodule": true, "input": input, "setup": submodule() }),
        json!({ "cancelledAtTheEnd": true, "input": input }),
        json!({ "stopped": true, "run": "run:1", "input": input }),
    ];
    for case in cases {
        assert_eq!(ends(case.clone()).await?, "main\n1\n", "{case}");
    }
    Ok(())
}

/// Another thread may start in a worktree as soon as it is there, and a command
/// that fails after it was committed leaves this one in it.
#[tokio::test]
async fn a_worktree_that_a_thread_uses_is_not_taken_back() -> Result<()> {
    let input = json!({ "branch": "wanted" });
    let other = json!(["thread:other"]);
    let cases = [
        json!({ "cancelledInASubmodule": true, "users": other, "input": input, "setup": submodule() }),
        json!({ "cancelledAtTheEnd": true, "users": other, "input": input }),
        json!({ "refuses": "after the commit", "users": ["thread:handoff"], "input": input }),
    ];
    for case in cases {
        assert_eq!(ends(case.clone()).await?, "main\nwanted\n2\n", "{case}");
    }
    Ok(())
}

#[tokio::test]
async fn a_branch_that_moved_stays() -> Result<()> {
    let case = json!({
        "refuses": "no",
        "whileBinding": "git commit -q --allow-empty -m theirs",
        "input": { "branch": "wanted" },
    });
    assert_eq!(ends(case).await?, "main\nwanted\n1\n");
    Ok(())
}
