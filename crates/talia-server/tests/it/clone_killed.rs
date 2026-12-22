//! A server that is killed in the middle of a clone, and the one after it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use rustix::process::{Pid, Signal, getpgid, kill_process, test_kill_process_group};
use serde_json::{Value, json};

use crate::client::Client;
use crate::server::{Home, PATIENCE, Server};

fn git(home: &Path, cwd: &Path, args: &[&str]) {
    let status = Command::new("git")
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(["-c", "user.name=t", "-c", "user.email=t@localhost"])
        .args(args)
        .current_dir(cwd)
        .status()
        .expect("git runs");
    assert!(status.success(), "git {args:?}");
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .expect("a folder")
        .map(|entry| entry.expect("an entry").file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

async fn until<T>(what: &str, mut found: impl FnMut() -> Option<T>) -> T {
    let looked = async {
        loop {
            if let Some(found) = found() {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let found = tokio::time::timeout(PATIENCE, looked).await;
    found.unwrap_or_else(|_| panic!("not in time: {what}"))
}

/// Kills what a test left running, however it ends.
struct Kill(Pid);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = kill_process(self.0, Signal::KILL);
    }
}

async fn call(client: &mut Client, method: &str, payload: Value) -> Value {
    let id = client.request(method, payload).await;
    let exit = client.next(&id).await["exit"].take();
    assert_eq!(exit["_tag"], "Success", "{method}: {exit}");
    exit["value"].clone()
}

fn start(project: &str, source: &Path, destination: &Path) -> Value {
    json!({
        "projectId": project,
        "title": "cloned",
        "createdAt": "2026-01-02T00:00:00.000Z",
        "remoteUrl": format!("ssh://git@example.invalid{}", source.display()),
        "destinationPath": destination,
    })
}

#[tokio::test]
async fn a_clone_cut_off_by_a_kill_is_taken_back_by_the_next_one() {
    let home = Home::new();
    let user = home.path().join("home");
    let source = home.path().join("source");
    std::fs::create_dir(&source).expect("a folder");
    git(&user, &source, &["init", "--quiet"]);
    std::fs::write(source.join("README"), "read me\n").expect("written");
    git(&user, &source, &["add", "-A"]);
    git(&user, &source, &["commit", "--quiet", "-m", "One"]);

    // An "ssh" that says where it is and then nothing, until it is let through.
    // By that name git does not first try it out to learn what it is.
    let over = home.path().join("over");
    std::fs::create_dir(&over).expect("a folder");
    let [ssh, open, pid] = ["ssh", "open", "pid"].map(|name| over.join(name));
    let script = format!(
        "#!/bin/sh\nfor last; do :; done\nif [ ! -e '{}' ]; then echo $$ > '{}'; exec sleep 600; fi\neval \"exec $last\"\n",
        open.display(),
        pid.display(),
    );
    std::fs::write(&ssh, script).expect("written");
    let executable = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&ssh, executable).expect("set");
    let config = format!("[core]\n\tsshCommand = {}\n", ssh.display());
    std::fs::write(user.join(".gitconfig"), config).expect("written");

    let destination: PathBuf = home.path().join("cloned");
    let server = Server::start(&home).await;
    let mut client = Client::connect(&server).await;
    let input = start("first", &source, &destination);
    call(&mut client, "projectClone.start", input).await;
    let transport = until("git reaches the other side", || {
        let text = std::fs::read_to_string(&pid).ok()?;
        Pid::from_raw(text.trim().parse().ok()?)
    })
    .await;
    let _transport = Kill(transport);
    let gits = getpgid(Some(transport)).expect("git's group");
    server.kill().await;

    // What is left, and git, which nothing told that the server is gone.
    let left = names(&destination);
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(left[0].starts_with(".talia-clone-"), "{left:?}");
    let folder = destination.join(&left[0]);
    assert_eq!(names(&folder), ["lock", "repo"]);
    assert_eq!(names(&folder.join("repo")), [".git"]);
    assert!(test_kill_process_group(gits).is_ok(), "git ended by itself");

    std::fs::write(&open, "").expect("written");
    let server = Server::start(&home).await;
    let mut client = Client::connect(&server).await;
    let input = start("second", &source, &destination);
    let answer = call(&mut client, "projectClone.start", input).await;
    assert_eq!(answer["projectId"], "first", "the project is there already");
    let clones = client.request("subscribeProjectClones", json!({})).await;
    loop {
        let message = client.next(&clones).await;
        let list = &message["values"][0];
        assert_ne!(list[0]["phase"], "failed", "{list}");
        if list[0]["phase"] == "done" {
            break;
        }
    }
    assert_eq!(names(&destination), [".git", "README"]);

    // The old git ends once its transport does, and takes nothing with it.
    kill_process(transport, Signal::KILL).expect("killed");
    until("the old git ends", || {
        test_kill_process_group(gits).is_err().then_some(())
    })
    .await;
    assert_eq!(names(&destination), [".git", "README"]);
    server.stop().await;
}
