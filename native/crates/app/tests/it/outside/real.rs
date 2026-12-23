//! What a link from outside comes to on a real server, handed to the running app as a second start
//! of it hands it over. The server's code host is a stand-in, its `ssh` serves a repository in the
//! test's own folder and https is rewritten to another: nothing leaves the machine.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use serde_json::json;
use talia_native::app::outside::{Claimed, claim_in};
use talia_native_client::outside::socket::{self, Claim, Delivery};
use talia_native_client::outside::{Arguments, Request, arguments};
use talia_native_testing::{PATIENCE, call};

use super::*;
use crate::issues::scripted_gh;

/// The running app's end of the socket.
struct Running {
    home: PathBuf,
    passed: mpsc::Receiver<(Request, Delivery)>,
}

impl Running {
    fn claim(home: &Home) -> Self {
        let home = home.path().join("home");
        let claim = socket::claim(&Store::in_home(&home), &Request::default());
        let Ok(Claim::Run(primary)) = claim else {
            panic!("another app runs");
        };
        let (pass, passed) = mpsc::channel();
        std::thread::spawn(move || {
            primary.serve(move |request, delivery| drop(pass.send((request, delivery))));
        });
        Self { home, passed }
    }

    /// Starts the app a second time with these words, as the system does for a link or an address.
    fn start_again(&self, runtime: &mut Runtime<App>, words: &[&str]) {
        let given = arguments(words.iter().map(OsString::from), None, &[]);
        let Arguments::Ask(request) = given else {
            panic!("{given:?}");
        };
        let store = Store::in_home(&self.home);
        let second = std::thread::spawn(move || {
            let Claimed::Ends(code) = claim_in(&store, request, None, false) else {
                return false;
            };
            format!("{code:?}") == format!("{:?}", ExitCode::SUCCESS)
        });
        let (request, delivery) = self.passed.recv_timeout(PATIENCE).expect("handed over");
        runtime.update(|app, tx| {
            delivery.open(|| {
                for target in request.targets {
                    app.open_from_outside(target, tx)?;
                }
                request.link.map_or(Ok(()), |link| app.open_link(link, tx))
            });
        });
        assert!(second.join().expect("it ends"), "the second start failed");
        until(runtime, "the link taken up", |runtime| {
            runtime.state.outside_waiting() == 0
        });
        settle(runtime);
    }
}

fn git(folder: &Path, args: &[&str]) -> String {
    let done = Command::new("git")
        .args([
            "-c",
            "user.name=Keeper",
            "-c",
            "user.email=keeper@example.com",
        ])
        .args(args)
        .current_dir(folder)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .expect("git runs");
    assert!(done.status.success(), "git {args:?}: {done:?}");
    String::from_utf8_lossy(&done.stdout).trim().to_owned()
}

/// The app, paired with `server`, once it shows the thread and knows what to run a new one with.
fn paired(home: &Home, link: &str) -> Runtime<App> {
    let host = host_with(Store::in_home(&home.path().join("home")), standing);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, link);
    until(&mut runtime, "the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some() && main.selection().is_some())
    });
    runtime
}

fn main_of(runtime: &Runtime<App>) -> &talia_native::app::Main {
    runtime.state.main().expect("a server")
}

fn host_says(name: &str, _: &[(String, Value)]) -> Option<Value> {
    (name == "PullRequestByNumber").then(|| {
        json!({"data": {"rateLimit": {"cost": 1}, "repository": {"pullRequest": {
            "number": 42, "title": "Trim the wick before dusk",
            "url": "https://github.com/Acme/App/pull/42",
            "baseRefName": "main", "headRefName": "wick-trim",
            "headRefOid": "0123456789abcdef0123456789abcdef01234567",
            "state": "OPEN", "isDraft": false, "mergedAt": null, "closedAt": null,
            "updatedAt": "2026-12-20T09:00:00Z", "isCrossRepository": false,
            "headRepository": {"name": "App", "nameWithOwner": "Acme/App"},
            "headRepositoryOwner": {"__typename": "Organization", "login": "Acme"},
        }}}})
    })
}

#[test]
fn a_link_checks_a_request_out_and_what_was_sent_meanwhile_starts_there() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let _host = scripted_gh(&home, host_says);
    let project = home.path().join("project");
    let remote = home.path().join("remote.git");
    let at = remote.display().to_string();
    git(&project, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    git(&project, &["commit", "-q", "--allow-empty", "-m", "first"]);
    git(&project, &["init", "-q", "--bare", "-b", "main", &at]);
    git(&project, &["push", "-q", &at, "main"]);
    git(&project, &["checkout", "-q", "-b", "wick-trim"]);
    git(
        &project,
        &["commit", "-q", "--allow-empty", "-m", "trimmed"],
    );
    let tip = git(&project, &["rev-parse", "HEAD"]);
    git(
        &project,
        &[
            "push",
            "-q",
            &at,
            "wick-trim:wick-trim",
            "wick-trim:refs/pull/42/head",
        ],
    );
    git(&project, &["checkout", "-q", "main"]);
    git(&project, &["branch", "-q", "-D", "wick-trim"]);
    // While `gate` is there, a fetch waits for the test to write into it.
    let gate = home.path().join("gate-ssh");
    let held = home.path().join("held");
    std::fs::write(
        home.path().join("bin/ssh"),
        format!(
            "#!/bin/sh\nif [ -p '{gate}' ]; then : > '{held}'; cat '{gate}' >/dev/null; fi\n\
             exec git upload-pack '{at}'\n",
            gate = gate.display(),
            held = held.display(),
        ),
    )
    .expect("a program");
    let ran = home.path().join("ran");
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        let script = json!({
            "type": "project.update", "commandId": "command-scripts", "projectId": PROJECT,
            "scripts": [{"id": "setup", "name": "Install", "icon": "configure",
                "command": format!("pwd >> '{}'", ran.display()),
                "runOnWorktreeCreate": true, "async": false}],
        });
        call(&session, "projects.mutate", &script).await;
        server.create_thread(&session, "thread-a", "The lamp").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let running = Running::claim(&home);
    let mut runtime = paired(&home, &link);
    until(&mut runtime, "the repository's name", |runtime| {
        let mut projects = main_of(runtime).view.shell.projects.iter();
        projects.any(|one| one.repository_identity.is_some())
    });

    let pr = "talia://new?pr=Acme%2FApp%2342";
    running.start_again(&mut runtime, &["--link", pr]);
    until(&mut runtime, "the question", |runtime| {
        says(runtime, "#42?")
    });
    assert!(!ran.exists(), "nothing runs before a press");
    assert_eq!(git(&project, &["branch", "--list", "wick-trim"]), "");

    let made = Command::new("mkfifo").arg(&gate).status();
    assert!(made.expect("mkfifo runs").success());
    answer(&mut runtime);
    until(&mut runtime, "the fetch", |_| held.exists());
    rest(&mut runtime);
    runtime.click("message");
    enter(&mut runtime, "Is the lamp on?");
    settle(&mut runtime);
    assert!(main_of(&runtime).sending_is_held());
    assert!(main_of(&runtime).new_draft().is_some());
    assert_eq!(main_of(&runtime).view.shell.threads.len(), 1);
    let thread = main_of(&runtime)
        .thread_id()
        .expect("a new thread")
        .to_owned();

    std::fs::write(&gate, "go\n").expect("the fetch reads");
    std::fs::remove_file(&gate).expect("the gate goes");
    until(&mut runtime, "the thread and its answer", |runtime| {
        let main = main_of(runtime);
        let listed = main.view.shell.thread(&thread).is_some();
        listed && main.new_draft().is_none() && !main.is_running()
    });
    until(&mut runtime, "the setup script", |_| {
        std::fs::read_to_string(&ran).is_ok_and(|said| said.ends_with('\n'))
    });
    let row = main_of(&runtime).view.shell.thread(&thread).expect("a row");
    let cwd = row.cwd.clone();
    assert_ne!(cwd, project.display().to_string());
    assert_eq!(row.branch.as_deref(), Some("wick-trim"));
    assert_eq!(git(Path::new(&cwd), &["rev-parse", "HEAD"]), tip);
    assert_eq!(git(&project, &["branch", "--show-current"]), "main");
    // Once, in the worktree.
    let said = std::fs::read_to_string(&ran).expect("it ran");
    let folders: Vec<_> = said.lines().map(std::fs::canonicalize).collect();
    assert_eq!(folders.len(), 1, "{said}");
    let worktree = std::fs::canonicalize(&cwd).expect("the worktree");
    assert!(
        folders[0].as_ref().is_ok_and(|one| *one == worktree),
        "{said}"
    );

    // The link again leads to that thread; the request's own address opens its page. Neither asks.
    runtime.update(|app, _| app.main_mut().expect("a server").open_thread("thread-a"));
    rest(&mut runtime);
    running.start_again(&mut runtime, &["--link", pr]);
    until(&mut runtime, "the request's thread", |runtime| {
        main_of(runtime).thread_id() == Some(thread.as_str())
    });
    assert!(!says(&runtime, "#42?"));
    rest(&mut runtime);
    let address = "https://github.com/Acme/App/pull/42";
    running.start_again(&mut runtime, &[address]);
    until(&mut runtime, "the request's page", |runtime| {
        let mut elements = runtime.elements().into_iter();
        elements.any(|one| one.accessible_name.as_deref() == Some("Close pull request"))
    });
    assert!(!says(&runtime, "#42?"));
    assert_eq!(main_of(&runtime).view.shell.threads.len(), 2);
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_link_clones_a_repository_and_puts_its_task_in_the_new_projects_thread() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let source = home.path().join("source");
    let bare = home.path().join("tower.git");
    std::fs::create_dir_all(&source).expect("a folder");
    git(&source, &["init", "-q", "-b", "main"]);
    std::fs::write(source.join("lamp.txt"), "off\n").expect("a file");
    git(&source, &["add", "."]);
    git(&source, &["commit", "-q", "-m", "first"]);
    let at = bare.display().to_string();
    git(&source, &["clone", "-q", "--bare", ".", &at]);
    let url = "https://gitea.invalid/harbour/tower";
    let config = format!("[url \"file://{at}\"]\n\tinsteadOf = {url}\n");
    std::fs::write(home.path().join("home/.gitconfig"), config).expect("its git configuration");
    let (server, link) = tokio.block_on(async {
        // Whatever the rewrite missed, git may read files only.
        let server = Server::start_with(&home, 0, &[("GIT_ALLOW_PROTOCOL", "file")]).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "thread-a", "The lamp").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let running = Running::claim(&home);
    let mut runtime = paired(&home, &link);

    let asked = "talia://new?repo=https%3A%2F%2Fgitea.invalid%2Fharbour%2Ftower&prompt=Trim";
    running.start_again(&mut runtime, &["--link", asked]);
    until(&mut runtime, "the question", |runtime| {
        says(runtime, "You don't have gitea.invalid/harbour/tower")
    });
    assert!(says(&runtime, &format!("From {url}")));
    assert_eq!(main_of(&runtime).view.shell.projects.len(), 1);
    answer(&mut runtime);
    new_thread_of(&mut runtime, "tower");
    until(&mut runtime, "the task", |runtime| {
        draft_words(runtime) == "Trim"
    });
    let main = main_of(&runtime);
    let mut projects = main.view.shell.projects.iter();
    let tower = projects
        .find(|one| one.title == "tower")
        .expect("the project");
    let folder = PathBuf::from(&tower.workspace_root);
    assert!(folder.starts_with(home.path()), "{}", folder.display());
    let held = std::fs::read_dir(&folder)
        .map(|all| all.flatten().map(|one| one.file_name()).collect::<Vec<_>>());
    assert!(
        folder.join("lamp.txt").is_file(),
        "{}: {held:?} {:?}",
        folder.display(),
        alerts(&runtime)
    );
    assert_eq!(main.view.shell.threads.len(), 1, "nothing was sent");
    assert_eq!(alerts(&runtime), Vec::<String>::new());
    drop(runtime);
    tokio.block_on(server.kill());
}
