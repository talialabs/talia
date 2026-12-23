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
    assert!(is_within(cwd, &folder), "{cwd:?}");
    assert!(!is_within(cwd, &folder.join("other")));
    assert!(carrying(&format!("TALIA_MAC_TEST={mark}")).contains(&sleeper.pid()));
    // Not by a part of the entry.
    assert!(!carrying(&format!("TALIA_MAC_TEST={mark}0")).contains(&sleeper.pid()));
    assert!(!carrying(&format!("MAC_TEST={mark}")).contains(&sleeper.pid()));
    assert!(!command_line(sleeper.pid()).is_empty());
    let pid = sleeper.pid();
    drop(sleeper);
    assert_eq!(folders(&[pid])[&pid], Folder::Gone);
}
