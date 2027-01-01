//! The processes of a Linux machine that carry a mark: a line in the environment
//! they were started with, which whatever they start has too. A Mac is asked
//! another way (`talia-mac`).

use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Between two looks at those that show no environment.
const PAUSE: Duration = Duration::from_millis(1);
/// How many looks there are at most, for all of them together.
const LOOKS: u32 = 1000;
/// After so many equal looks a process has none, and does not only make way for
/// another program.
const SAME: u32 = 20;

/// Calls `found` with the number and the folder in `/proc` of every other process
/// that is `of` those asked for and has `line` in its environment, as soon as it is
/// known. It reads `/proc` and can wait a little, so it blocks.
pub fn each(line: &str, of: impl Fn(&Path) -> bool, found: impl FnMut(i32, &Path)) {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return;
    };
    let all = entries.flatten().filter_map(|entry| {
        let pid: i32 = entry.file_name().to_str()?.parse().ok()?;
        Some((pid, entry.path()))
    });
    let all = all.filter(|(pid, folder)| std::process::id().cast_signed() != *pid && of(folder));
    look(line, all, || std::thread::sleep(PAUSE), found);
}

/// One that shows no environment: it has none, or is making way for another
/// program (`exec`), and then shows none for a moment.
struct Silent {
    pid: i32,
    folder: PathBuf,
    empty_at: Option<String>,
    same: u32,
}

/// Those that show none are looked at again together, so that many of them cost no
/// more time than one.
fn look(
    line: &str,
    all: impl Iterator<Item = (i32, PathBuf)>,
    mut pause: impl FnMut(),
    mut found: impl FnMut(i32, &Path),
) {
    let mut buffer = vec![0; 256 << 10];
    let mut is_silent = |pid: i32, folder: &Path| {
        let Ok(environ) = environment(folder, &mut buffer) else {
            return false;
        };
        if environ
            .split(|byte| *byte == 0)
            .any(|held| held == line.as_bytes())
        {
            found(pid, folder);
        }
        // One that has ended has no program any more.
        environ.is_empty() && std::fs::read_link(folder.join("exe")).is_ok()
    };
    let mut silent: Vec<_> = all
        .filter(|(pid, folder)| is_silent(*pid, folder))
        .map(|(pid, folder)| Silent {
            empty_at: empty_at(&folder),
            pid,
            folder,
            same: 0,
        })
        .collect();
    for _ in 0..LOOKS {
        if silent.is_empty() {
            return;
        }
        pause();
        silent.retain_mut(|one| {
            if !is_silent(one.pid, &one.folder) {
                return false;
            }
            let now = empty_at(&one.folder);
            let is_same = now.is_some() && now == one.empty_at;
            one.same = if is_same { one.same + 1 } else { 0 };
            one.empty_at = now;
            one.same < SAME
        });
    }
}

/// The whole environment of a process, by one read: when the process starts another
/// program between two, the second one gives nothing, and the lines behind are
/// missing. An error: it is gone, or somebody else's.
fn environment<'a>(folder: &Path, buffer: &'a mut Vec<u8>) -> std::io::Result<&'a [u8]> {
    loop {
        let mut file = File::open(folder.join("environ"))?;
        // It can fail in the same moment, and is then looked at again.
        let length = file.read(buffer).unwrap_or(0);
        // Linux takes no more than 6 MB.
        if length < buffer.len() || length >= 8 << 20 {
            return Ok(&buffer[..length]);
        }
        buffer.resize(2 * length, 0);
    }
}

/// Where the environment of a process is, when there is nothing in it. One that is
/// being made is for a moment the same to look at as one that stays empty.
fn empty_at(folder: &Path) -> Option<String> {
    let stat = std::fs::read(folder.join("stat")).ok()?;
    let stat = String::from_utf8_lossy(&stat);
    // `env_start` and `env_end` are the 50th and 51st, the name in brackets the 2nd.
    let mut fields = stat.rsplit(')').next()?.split(' ');
    let (start, end) = (fields.nth(48)?, fields.next()?);
    (start != "0" && start == end).then(|| start.to_owned())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::process::{Child, Command};

    use super::*;

    /// Ended with the test, however that ends.
    struct Running(Vec<Child>);

    impl Drop for Running {
        fn drop(&mut self) {
            for one in &mut self.0 {
                let _ = one.kill();
                let _ = one.wait();
            }
        }
    }

    impl Running {
        fn pids(&self) -> Vec<i32> {
            self.0.iter().map(|one| one.id().cast_signed()).collect()
        }
    }

    fn sorted(mut pids: Vec<i32>) -> Vec<i32> {
        pids.sort_unstable();
        pids
    }

    /// With an environment of several KB, as an agent has it.
    #[test]
    fn a_process_is_found_also_while_it_changes_its_program() {
        // Starts itself anew for ever, in the same process.
        let again = r#"exec /bin/sh -c "$0" "$0""#;
        let line = format!("TALIA_TEST_MARK=again-{}", std::process::id());
        let (name, mark) = line.split_once('=').unwrap();
        let running = Running(
            (0..40)
                .map(|_| {
                    let mut one = Command::new("/bin/sh");
                    one.args(["-c", again, again]).env_clear();
                    one.envs((0..60).map(|at| (format!("A{at}"), "x".repeat(64))));
                    one.env(name, mark).spawn().unwrap()
                })
                .collect(),
        );
        for _ in 0..5 {
            let mut found = Vec::new();
            each(&line, |_| true, |pid, _| found.push(pid));
            assert_eq!(sorted(found), sorted(running.pids()));
        }
    }

    #[test]
    fn many_without_an_environment_are_waited_for_together() {
        let start = |_| {
            let mut one = Command::new("/bin/sleep");
            one.arg("600").env_clear().spawn().unwrap()
        };
        let running = Running((0..20).map(start).collect());
        let all = running.pids().into_iter();
        let all: Vec<_> = all
            .map(|pid| (pid, PathBuf::from(format!("/proc/{pid}"))))
            .collect();
        // Each is `sleep` by now.
        while all.iter().any(|(_, folder)| empty_at(folder).is_none()) {
            std::thread::yield_now();
        }
        let mut pauses = 0;
        look(
            "A=b",
            all.into_iter(),
            || pauses += 1,
            |_, _| panic!("found"),
        );
        assert_eq!(pauses, SAME);
    }

    #[test]
    fn a_large_environment_is_read_whole() {
        let mut one = Command::new("/bin/sleep");
        one.arg("600").env_clear();
        one.envs((0..6).map(|at| (format!("A{at}"), "x".repeat(100 << 10))));
        let running = Running(vec![one.env("LAST", "mark").spawn().unwrap()]);
        let mut found = Vec::new();
        each("LAST=mark", |_| true, |pid, _| found.push(pid));
        assert_eq!(found, running.pids());
    }
}
