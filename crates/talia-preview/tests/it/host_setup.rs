//! A machine that is not set up for the browser. The browser is a script that
//! says what the real one says there and ends: nothing of the machine is
//! touched.

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use serde_json::Value;
use talia_preview::chrome::{sandbox_blocked, setup_command};

use crate::support::Server;

fn browser_that_says(folder: &Path, said: &str) -> anyhow::Result<PathBuf> {
    let script = folder.join("chrome-headless-shell");
    std::fs::write(&script, format!("#!/bin/sh\necho '{said}' >&2\nexit 1\n"))?;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))?;
    Ok(script)
}

/// What a viewer is told.
async fn told(said: &str) -> anyhow::Result<(Value, Value, String)> {
    let folder = tempfile::tempdir()?;
    let browser = browser_that_says(folder.path(), said)?;
    let server = Server::start(Some(&browser)).await?;
    let tab = server.open_tab("localhost:1").await?;
    let mut viewer = server.watch(&tab, "operator").await?;
    let message = viewer
        .until_said(|said| said["type"] == "hostSetup")
        .await?;
    let (code, reason) = viewer.until_closed().await?;
    assert_eq!(code, 4503);
    let home = server.home.path().display().to_string();
    server.stop().await?;
    Ok((message, serde_json::from_str(&reason)?, home))
}

#[tokio::test]
async fn a_blocked_sandbox_names_the_command() -> anyhow::Result<()> {
    let (message, reason, home) = told("FATAL: No usable sandbox!").await?;
    let command = message["command"].as_str().unwrap_or_default();
    assert_eq!(message["need"], "sandbox");
    assert!(command.starts_with("sudo "), "{command}");
    let chosen = format!(" browser setup --base-dir {home}");
    assert!(command.ends_with(&chosen), "{command}");
    assert_eq!(reason["need"], "sandbox");
    Ok(())
}

// Libraries are looked for with `ldd`, on Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn missing_libraries_name_the_command() -> anyhow::Result<()> {
    let said = "x: error while loading shared libraries: libnss3.so: cannot open";
    let (message, reason, _) = told(said).await?;
    let command = message["command"].as_str().unwrap_or_default();
    assert_eq!(message["need"], "libraries");
    assert_eq!(reason["need"], "libraries");
    Ok(())
}

#[test]
fn only_a_chosen_home_is_on_the_command_line() {
    let environment = vec![(OsString::from("HOME"), OsString::from("/home/u"))];
    let command = |base_dir: &str| {
        let executable = Path::new("/opt/talia/talia");
        setup_command(executable, &environment, Path::new(base_dir))
    };
    assert_eq!(
        command("/home/u/.talia"),
        "sudo /opt/talia/talia browser setup"
    );
    assert_eq!(
        command("/srv/my data"),
        "sudo /opt/talia/talia browser setup --base-dir '/srv/my data'"
    );
}

#[test]
fn a_sandbox_is_known_blocked_without_a_profile() -> anyhow::Result<()> {
    let top = tempfile::tempdir()?;
    let at = |path: &str| top.path().join(path);
    assert!(!sandbox_blocked(top.path()));
    let restriction = at("proc/sys/kernel/apparmor_restrict_unprivileged_userns");
    std::fs::create_dir_all(restriction.parent().unwrap_or(top.path()))?;
    std::fs::write(&restriction, "0\n")?;
    assert!(!sandbox_blocked(top.path()));
    std::fs::write(&restriction, "1\n")?;
    assert!(sandbox_blocked(top.path()));
    std::fs::create_dir_all(at("etc/apparmor.d"))?;
    for whose in ["talia", "t3"] {
        let profile = at(&format!("etc/apparmor.d/{whose}-chrome-headless-shell"));
        std::fs::write(&profile, "")?;
        assert!(!sandbox_blocked(top.path()), "{whose}");
        std::fs::remove_file(&profile)?;
    }
    Ok(())
}
