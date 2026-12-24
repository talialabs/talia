use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, UNIX_EPOCH};

use super::*;

/// A process in `folder` with `mark` in its environment. Not `/bin/sleep`: a
/// Mac does not show the environment of its own programs.
struct Sleeper(Child);

impl Sleeper {
    fn start(folder: &Path, mark: &str) -> Self {
        let mut child = Command::new(std::env::current_exe().expect("this program"))
            .args(["tests::sleeps", "--exact", "--nocapture", "--ignored"])
            .current_dir(folder)
            .env("TALIA_MAC_TEST", mark)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("a sleeper");
        let said = BufReader::new(child.stdout.take().expect("a pipe")).lines();
        let mut said = said.map_while(Result::ok);
        assert!(said.any(|line| line.contains("asleep")), "not started");
        Self(child)
    }

    fn pid(&self) -> i32 {
        i32::try_from(self.0.id()).expect("an id")
    }
}

impl Drop for Sleeper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "what the other tests start"]
fn sleeps() {
    if std::env::var_os("TALIA_MAC_TEST").is_some() {
        println!("asleep");
        // Until it is killed.
        std::thread::park();
    }
}

#[test]
fn a_line_of_ps_is_read() {
    let read = line("  71  1  501  71 S+   Wed Dec  2 08:05:09 2026     Google Chrome He");
    let read = read.expect("a process");
    assert_eq!(
        (read.pid, read.parent, read.user, read.group),
        (71, 1, 501, 71)
    );
    assert!(!read.zombie);
    assert_eq!(read.name, "Google Chrome He");
    let at = read
        .started
        .and_then(|at| at.duration_since(UNIX_EPOCH).ok());
    assert_eq!(at, Some(Duration::from_secs(1_796_198_709)));
    assert!(line("9 1 0 9 Z Wed Dec 23 08:05:09 2026 x").is_some_and(|it| it.zombie));
    assert!(line("garbage").is_none());
}

#[test]
fn a_process_is_found_by_its_folder_and_its_mark() {
    let folder = tempfile::tempdir().expect("a folder");
    let folder = folder.path().canonicalize().expect("its path");
    let mark = format!("mark-{}", std::process::id());
    let sleeper = Sleeper::start(&folder, &mark);
    let all = processes().expect("the list");
    let listed = all.iter().find(|it| it.pid == sleeper.pid());
    let listed = listed.expect("the sleeper");
    assert_eq!(
        listed.parent,
        i32::try_from(std::process::id()).expect("an id")
    );
    assert!(listed.started.is_some() && !listed.name.is_empty());
    let found = folders(&[sleeper.pid()]);
    let Folder::In(cwd) = &found[&sleeper.pid()] else {
        panic!("{found:?}");
    };
    assert_eq!(is_within(cwd, &folder), Some(true), "{cwd:?}");
    assert_eq!(is_within(cwd, &folder.join("other")), Some(false));
    assert!(carrying(&format!("TALIA_MAC_TEST={mark}")).contains(&sleeper.pid()));
    // Not by a part of the entry.
    assert!(!carrying(&format!("TALIA_MAC_TEST={mark}0")).contains(&sleeper.pid()));
    assert!(!carrying(&format!("MAC_TEST={mark}")).contains(&sleeper.pid()));
    let pid = sleeper.pid();
    let said = &arguments(&[pid])[&pid];
    let given = ["tests::sleeps", "--exact", "--nocapture", "--ignored"];
    assert_eq!(said[1..], given.map(OsString::from));
    drop(sleeper);
    assert_eq!(folders(&[pid])[&pid], Folder::Gone);
    assert!(arguments(&[pid]).is_empty());
}

/// A list that `ps` did not finish is no list.
#[test]
fn half_a_list_is_none() {
    let start = "Wed Dec 23 08:05:09 2026";
    let whole = format!("1 0 0 1 Ss {start} launchd\n7 1 501 7 S {start} talia\n");
    assert_eq!(table(&whole, 7).map(|all| all.len()), Some(2));
    assert_eq!(table(&whole, 8), None, "without the one that asks");
    assert_eq!(table(&format!("{whole}9 1 50"), 7), None, "a line cut off");
    assert_eq!(table("", 7), None);
}

#[test]
fn a_program_that_is_missing_fails_or_hangs_says_nothing() {
    let limit = Duration::from_secs(30);
    assert_eq!(said(&mut Command::new("/nowhere/ps"), limit), None);
    let failed = said(Command::new("/bin/sh").args(["-c", "exit 1"]), limit);
    assert_eq!(failed, Some((false, String::new())));
    let mut hangs = Command::new("/bin/sh");
    hangs.args(["-c", "exec sleep 600"]);
    assert_eq!(said(&mut hangs, Duration::from_millis(20)), None);
}

#[test]
fn only_a_path_from_the_root_is_a_folder() {
    let at = |cwd: Option<&str>, gone| folder_of(cwd.map(Path::new), || gone);
    assert_eq!(at(Some("/a"), false), Folder::In("/a".into()));
    for none in [None, Some(""), Some("a")] {
        assert_eq!(at(none, false), Folder::Unknown, "{none:?}");
        assert_eq!(at(none, true), Folder::Gone, "{none:?}");
    }
}

/// Another name for the folder counts; one that cannot be looked at does not
/// say no.
#[test]
fn a_folder_that_cannot_be_looked_at_cannot_be_told() {
    let folder = tempfile::tempdir().expect("a folder");
    let real = folder.path().join("real");
    std::fs::create_dir_all(real.join("inside")).expect("made");
    std::os::unix::fs::symlink(&real, folder.path().join("link")).expect("linked");
    let link = folder.path().join("link/inside");
    assert_eq!(is_within(&link, &real), Some(true));
    assert_eq!(is_within(&real, &folder.path().join("gone")), Some(false));
    // Too long a name cannot be looked up at all.
    let long = folder.path().join("a".repeat(300));
    assert_eq!(is_within(&real, &long), None);
    assert_eq!(is_within(&long, &real), None);
}

/// Upstream's rows (`ClaudeAgentSdkQueryRunner.test.ts`, "spares LaunchServices
/// .app bundles but still stops other marked macOS jobs").
#[test]
fn an_app_that_was_opened_is_spared() {
    let row = |pid, parent| Process {
        pid,
        parent,
        user: 501,
        group: pid,
        zombie: false,
        started: None,
        name: String::new(),
    };
    let all = [
        row(4728, 1),
        row(4729, 4728),
        row(5100, 1),
        row(6001, 6000),
        row(7000, 1),
    ];
    let marked = [4728, 4729, 5100, 6001];
    let app = "/Applications/My App.app/Contents/MacOS/My App";
    let known = |_: &BTreeSet<i32>| {
        HashMap::from([
            (4728, app.to_owned()),
            (5100, "/usr/local/bin/node".to_owned()),
        ])
    };
    assert_eq!(to_end(&marked, &all, 2, known), [5100, 6001]);
    // A program that is not known spares what launchd holds, never a job under
    // a parent that lives.
    assert_eq!(to_end(&marked, &all, 2, |_| HashMap::new()), [6001]);
}

/// The server can itself be an app's: all below it is its agents'.
#[test]
fn what_is_below_the_server_is_ended() {
    let row = |pid, parent| Process {
        pid,
        parent,
        user: 501,
        group: pid,
        zombie: false,
        started: None,
        name: String::new(),
    };
    let all = [row(10, 1), row(11, 10), row(12, 11), row(13, 12)];
    let asked = |_: &BTreeSet<i32>| -> HashMap<i32, String> { panic!("nothing is under launchd") };
    assert_eq!(to_end(&[12, 13], &all, 11, asked), [12, 13]);
    assert!(is_app("/a/B.APP/Contents/macos/b"));
    for no in [
        "node",
        "/.app/Contents/MacOS/x",
        "/a/B.app/Contents/MacOS/",
        "/a/B.app/Contents/Resources/x",
    ] {
        assert!(!is_app(no), "{no}");
    }
}

/// A real Mac: what is orphaned goes to launchd, and only the app stays.
#[cfg(target_os = "macos")]
#[test]
fn a_real_app_is_spared_and_a_job_is_not() {
    let folder = tempfile::tempdir().expect("a folder");
    let folder = folder.path().canonicalize().expect("its path");
    let own = std::env::current_exe().expect("this program");
    let bundle = folder.join("Some.app/Contents/MacOS");
    std::fs::create_dir_all(&bundle).expect("a bundle");
    let (app, job) = (bundle.join("Some"), folder.join("job"));
    let mark = format!("app-{}", std::process::id());
    let [app, job] = [app, job].map(|program| {
        std::fs::copy(&own, &program).expect("copied");
        // The shell ends at once, and launchd takes what it started.
        let said = Command::new("/bin/sh")
            .args([
                "-c",
                "\"$0\" tests::sleeps --exact --ignored >/dev/null 2>&1 & echo $!",
            ])
            .arg(&program)
            .env("TALIA_MAC_TEST", &mark)
            .output()
            .expect("started");
        let pid = String::from_utf8_lossy(&said.stdout).trim().parse::<i32>();
        pid.expect("its number")
    });
    let line = format!("TALIA_MAC_TEST={mark}");
    while !(carrying(&line).contains(&app) && carrying(&line).contains(&job)) {
        std::thread::yield_now();
    }
    end_marked(&line);
    while !is_gone(job) {
        std::thread::yield_now();
    }
    assert!(!is_gone(app), "the app is the person's");
    let _ = Pid::from_raw(app).map(|pid| kill_process(pid, Signal::KILL));
}

/// Says which of this user's processes tell no folder: each of them keeps
/// every worktree. `cargo test -p talia-mac -- --ignored --nocapture no_folder`
#[test]
#[ignore = "says what this machine does"]
fn who_tells_no_folder() {
    let all = processes().expect("the list");
    let own = i32::try_from(std::process::id()).expect("an id");
    let user = all.iter().find(|it| it.pid == own).expect("this one").user;
    let mine: Vec<&Process> = all
        .iter()
        .filter(|it| it.user == user && !it.zombie)
        .collect();
    let pids: Vec<i32> = mine.iter().map(|it| it.pid).collect();
    let told = folders(&pids);
    let unknown: Vec<String> = mine
        .iter()
        .filter(|it| told[&it.pid] == Folder::Unknown)
        .map(|it| {
            let command = ps(&["-ww", "-o", "command=", "-p", &it.pid.to_string()]);
            let command = command.map(|(_, said)| said).unwrap_or_default();
            format!("{} {} {}", it.pid, it.name, command.trim())
        })
        .collect();
    let count = (unknown.len(), mine.len());
    println!("{} of {} processes tell no folder", count.0, count.1);
    for one in unknown {
        println!("  {one}");
    }
}
