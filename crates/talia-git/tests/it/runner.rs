//! The runner, driven through a stand-in `git` script.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

use talia_git::{Error, GIT_INDEX_LOCKED_DETAIL, GitDriver, GitSettings};
use tokio_util::sync::CancellationToken;

use crate::support::{Counter, env};

fn scripted(dir: &Path, script: &str) -> GitDriver {
    let program = dir.join("fake-git");
    std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut settings = GitSettings::new(env(dir));
    settings
        .env
        .insert("GIT_DIR".into(), "/somewhere/else".into());
    settings.env.insert("GIT_CONFIG_COUNT".into(), "1".into());
    settings.ceiling = Some(dir.join("ceiling"));
    settings.program = program;
    GitDriver::new(settings, Arc::new(Counter::default()))
}

#[tokio::test]
async fn hardens_the_environment() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("env");
    let driver = scripted(
        dir.path(),
        &format!("env > '{}'; echo \"$@\"", out.display()),
    );
    driver.list_workspace_files(dir.path()).await.unwrap();
    let text = std::fs::read_to_string(out).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert!(!lines.iter().any(|line| line.starts_with("GIT_DIR=")));
    for expected in [
        "LANGUAGE=C",
        "GIT_CONFIG_COUNT=4",
        "GIT_CONFIG_KEY_1=safe.bareRepository",
        "GIT_CONFIG_VALUE_1=explicit",
        "GIT_CONFIG_KEY_2=maintenance.auto",
        "GIT_CONFIG_KEY_3=gc.auto",
        "GIT_CONFIG_VALUE_3=0",
    ] {
        assert!(lines.contains(&expected), "{expected} missing");
    }
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("GIT_CEILING_DIRECTORIES="))
    );
}

#[tokio::test]
async fn reports_failures_in_upstream_words() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().display();
    let driver = scripted(dir.path(), "echo boom >&2; exit 3");
    let error = driver.init_repository(dir.path()).await.unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "VCS process failed in GitVcsDriver.initRepository: git ({cwd}) exited with 3 - Process exited with a non-zero status."
        )
    );
    let driver = scripted(
        dir.path(),
        "echo \"fatal: Unable to create '/r/.git/index.lock': File exists.\" >&2; exit 128",
    );
    let Error::Exit(exit) = driver.init_repository(dir.path()).await.unwrap_err() else {
        panic!("not an exit error");
    };
    assert_eq!(exit.detail, GIT_INDEX_LOCKED_DETAIL);
    assert_eq!(exit.at.argument_count, 3);
}

/// Whether any process of the group `leader` led is still alive.
fn group_alive(pid_file: &Path) -> bool {
    let pid: i32 = std::fs::read_to_string(pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    std::process::Command::new("kill")
        .args(["-0", "--", &format!("-{pid}")])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

#[tokio::test]
async fn cancel_kills_the_whole_group() {
    let dir = tempfile::tempdir().unwrap();
    let pid = dir.path().join("pid");
    let ready = dir.path().join("ready");
    let status = std::process::Command::new("mkfifo")
        .arg(&ready)
        .status()
        .unwrap();
    assert!(status.success());
    // A grandchild holds the pipes, as a hook would.
    let driver = scripted(
        dir.path(),
        &format!(
            "echo $$ > '{}'; sleep 600 & echo > '{}'; wait",
            pid.display(),
            ready.display()
        ),
    );
    let cancel = CancellationToken::new();
    let running = tokio::spawn({
        let driver = driver.with_cancel(cancel.clone());
        let cwd = dir.path().to_owned();
        async move { driver.init_repository(&cwd).await }
    });
    tokio::fs::read(&ready).await.unwrap();
    cancel.cancel();
    assert!(matches!(running.await.unwrap(), Err(Error::Cancelled)));
    assert!(!group_alive(&pid));
}
