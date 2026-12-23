//! The review guide of a pull request on the real server: asked for, written by a scripted agent
//! from a checkout of the made-up `Acme/App`, read, walked, and written again after a push. GitHub
//! is the scripted `gh`; its repository is a bare one here, which a scripted `ssh` serves.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use rune::{Env, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Screen};
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_testing::{Home, Server, server_program};

use crate::issues::scripted_gh;
use crate::pull_review::reach;
use crate::pulls::says;
use crate::server::{now, until};
use crate::{FRAME, enter, settle};

/// The head GitHub reports now.
static HEAD: Mutex<String> = Mutex::new(String::new());

/// The agent that writes guides: one stop for `src/lamp.ts`, titled by how often it was asked.
/// Everything else goes to the server's scripted `claude`.
const WRITER: &str = r##"#!/usr/bin/env python3
import json, os, sys
args = sys.argv[1:]
schema = args[args.index("--json-schema") + 1] if "--json-schema" in args[:-1] else ""
if "-p" in args and '"stops"' in schema:
    sys.stdin.read()
    with open("@ASKED@", "a") as asked:
        asked.write("asked\n")
    count = len(open("@ASKED@").readlines())
    stop = lambda title, path, side: {"title": title, "summary": "What it does.",
        "attention": None, "files": [], "notes": [], "questions": ["What if it fails?"],
        "excerpts": [{"path": path, "side": side, "start": 1, "end": 2, "caption": "Here"}]}
    stops = [stop("The lamp, written %d" % count, "src/lamp.ts", "new"),
             stop("The keeper", "keeper.md", "new")]
    print(json.dumps({"type": "result", "structured_output": {"stops": stops}}))
    sys.exit(0)
os.execv("@FAKE@", ["@FAKE@", *args])
"##;

fn program(path: &Path, words: &str) {
    std::fs::write(path, words).expect("a script");
    let run = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(path, run).expect("a program");
}

fn git(home: &Home, folder: &Path, args: &[&str]) -> String {
    let done = Command::new("git")
        .args(args)
        .current_dir(folder)
        .env("HOME", home.path().join("home"))
        .env("GIT_AUTHOR_NAME", "Octo")
        .env("GIT_AUTHOR_EMAIL", "octo@example.com")
        .env("GIT_COMMITTER_NAME", "Octo")
        .env("GIT_COMMITTER_EMAIL", "octo@example.com")
        .output()
        .expect("git");
    assert!(done.status.success(), "git {args:?}: {done:?}");
    String::from_utf8_lossy(&done.stdout).trim().to_owned()
}

/// Commits `files` on the branch of the pull request and has `origin` serve it.
fn push(home: &Home, work: &Path, files: &[(&str, &str)]) {
    for (file, words) in files {
        let path = work.join(file);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("a folder");
        std::fs::write(path, words).expect("a file");
    }
    git(home, work, &["add", "."]);
    git(home, work, &["commit", "--quiet", "-m", "a change"]);
    let to = home.path().join("origin.git").display().to_string();
    let spec = ["HEAD:refs/heads/feature/one", "HEAD:refs/pull/7/head"];
    git(home, work, &["push", "--quiet", &to, spec[0], spec[1]]);
    *HEAD.lock().expect("the head") = git(home, work, &["rev-parse", "HEAD"]);
}

/// The repository of the host: `main`, and one change of it on the pull request's branch.
fn origin(home: &Home) -> PathBuf {
    let bare = home.path().join("origin.git").display().to_string();
    git(home, home.path(), &["init", "--quiet", "--bare", &bare]);
    let work = home.path().join("work");
    std::fs::create_dir_all(&work).expect("a folder");
    git(home, &work, &["init", "--quiet", "-b", "main"]);
    std::fs::write(work.join("readme"), "A lighthouse.\n").expect("a file");
    git(home, &work, &["add", "."]);
    git(home, &work, &["commit", "--quiet", "-m", "the start"]);
    git(home, &work, &["push", "--quiet", &bare, "main"]);
    let files = [
        (
            "src/lamp.ts",
            "export const lamp = true;\nexport const keeper = 1;\n",
        ),
        ("keeper.md", "# The keeper\nTurns the lamp.\n"),
    ];
    push(home, &work, &files);
    work
}

fn says_github(name: &str, asked: &[(String, Value)]) -> Option<Value> {
    let body = &asked.last()?.1;
    let operation = crate::real_rows::name_of(name, body);
    let mut answer = crate::real_rows::github_says(name, asked)?;
    let head = HEAD.lock().expect("the head").clone();
    if operation == "PullRequestCore" {
        answer["data"]["repository"]["pullRequest"]["headRefOid"] = json!(head);
    }
    Some(answer)
}

/// The app paired to the server, on the page of the pull request's guide.
fn open(home: &Home, link: &str, store: &str) -> Runtime<App> {
    let host = host_with(Store::in_home(&home.path().join(store)), now);
    // Wide enough for the list of stops beside the stop, which says how many are read.
    let wide = (SIZE.0 + 600.0, SIZE.1);
    let mut runtime = host.headless_runtime_with_on_ready(wide, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, link);
    until(
        &mut runtime,
        "opening the thread",
        |runtime| matches!(&runtime.state.screen, Screen::Main(main) if main.thread().is_some()),
    );
    press(&mut runtime, "open-pulls");
    press(&mut runtime, "pull:github.com:Acme/App#7");
    press(&mut runtime, "pull-tab-guide");
    runtime
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    until(runtime, key, |runtime| runtime.find(key).is_some());
    reach(runtime, key);
}

fn reads(runtime: &mut Runtime<App>, words: &str) {
    until(runtime, words, |runtime| says(runtime, words));
    settle(runtime);
}

#[test]
fn a_review_guide_is_written_read_and_rewritten_on_a_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let _github = scripted_gh(&home, says_github);
    let work = origin(&home);
    let bare = home.path().join("origin.git").display().to_string();
    program(
        &home.path().join("bin/ssh"),
        &format!(
            "#!/bin/sh\nfor last; do :; done\ncase \"$last\" in\n  git-upload-pack*) \
             exec git-upload-pack '{bare}' ;;\nesac\nexit 255\n"
        ),
    );
    let asked = home.path().join("asked");
    let fake = server_program().with_file_name("fake-claude");
    let writer = home.path().join("writer.py");
    program(
        &writer,
        &WRITER
            .replace("@ASKED@", &asked.display().to_string())
            .replace("@FAKE@", &fake.display().to_string()),
    );
    let settings = json!({
        "reviewGuidesEnabled": true,
        "textGenerationModelSelection":
            {"instanceId": "claudeAgent", "model": "claude-sonnet-4-6"},
        "providerInstances": {"claudeAgent": {
            "driver": "claudeAgent", "enabled": true, "config": {"binaryPath": writer},
        }},
    });
    let file = home.path().join("base/userdata/settings.json");
    std::fs::write(file, settings.to_string()).expect("the settings");
    let (server, first, second) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let first = server.new_pairing_url(&session).await;
        let second = server.new_pairing_url(&session).await;
        (server, first, second)
    });
    let mut runtime = open(&home, &first, "home");
    reads(&mut runtime, "No review guide yet");

    press(&mut runtime, "pull-guide-write");
    reads(&mut runtime, "The lamp, written 1");
    reads(&mut runtime, "0 of 2 read");
    // The excerpt is of the diff as GitHub gives it, which is another one than the checkout's.
    press(&mut runtime, "pull-stop-on");
    reads(&mut runtime, "Stop 2 of 2");
    reads(&mut runtime, "1 of 2 read");

    // What was read stays read when the page is left and opened again.
    press(&mut runtime, "pull-tab-summary");
    press(&mut runtime, "pull-tab-guide");
    reads(&mut runtime, "1 of 2 read");
    press(&mut runtime, "pulls-close");
    press(&mut runtime, "pull:github.com:Acme/App#7");
    press(&mut runtime, "pull-tab-guide");
    reads(&mut runtime, "Stop 2 of 2");
    reads(&mut runtime, "1 of 2 read");

    // Another screen of the same server reads the guide the server keeps; its marks are its own.
    let mut other = open(&home, &second, "other");
    reads(&mut other, "The lamp, written 1");
    reads(&mut other, "0 of 2 read");
    drop(other);

    // After a push it says that it is older, and is written again.
    push(&home, &work, &[("keeper.md", "# The keeper\nSleeps.\n")]);
    press(&mut runtime, "pulls-close");
    press(&mut runtime, "pulls-refresh");
    press(&mut runtime, "pull:github.com:Acme/App#7");
    press(&mut runtime, "pull-tab-guide");
    reads(&mut runtime, "Written before the latest push.");
    press(&mut runtime, "pull-guide-write");
    reads(&mut runtime, "The lamp, written 2");
    let made = std::fs::read_to_string(&asked).expect("the agent was asked");
    assert_eq!(made.lines().count(), 2, "{made}");

    drop(runtime);
    tokio.block_on(server.kill());
}
