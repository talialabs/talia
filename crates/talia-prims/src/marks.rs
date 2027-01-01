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
/// After so many looks in a row that find no process there, it has ended.
const GONE: u32 = 3;

/// Calls `found` with the number and the folder in `/proc` of every other process
/// that has `line` in its environment, as soon as it is known. It reads `/proc` and
/// can wait a little, so it blocks.
///
/// What is found had the line when it was read a moment before, whoever had its
/// number earlier: one that got the number of an ended process is not taken for it.
pub fn each(line: &str, found: impl FnMut(i32, &Path)) {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return;
    };
    let all = entries.flatten().filter_map(|entry| {
        let pid: i32 = entry.file_name().to_str()?.parse().ok()?;
        Some((pid, entry.path()))
    });
    let all = all.filter(|(pid, _)| std::process::id().cast_signed() != *pid);
    look(line, all, || std::thread::sleep(PAUSE), found);
}

/// One that shows no environment: it has none, or is making way for another
/// program (`exec`), and then shows none for a moment.
struct Silent {
    pid: i32,
    folder: PathBuf,
    why: Why,
    same: u32,
}

/// Why nothing is shown.
#[derive(PartialEq, Eq)]
enum Why {
    /// It is being made.
    Changes,
    /// There is nothing in it. One that is being made is for a moment the same to
    /// look at as one that stays empty, so the place is kept.
    EmptyAt(String),
    /// It may not be read, though the process is this user's. That is so for a
    /// moment when another thread than the first one starts the program, and for
    /// good with a program that lets nobody look.
    Closed,
    /// There is no such process. That can be wrong for a moment: the kernel looks
    /// for the process by its number and then notes the number of what it found,
    /// and a thread that starts a program takes the number of the first one. What
    /// was opened in between belongs to a number that is gone.
    Gone,
}

impl Why {
    /// How many equal looks are enough.
    fn looks(&self) -> u32 {
        match self {
            Self::Changes => LOOKS,
            Self::EmptyAt(_) | Self::Closed => SAME,
            // The look before the first pause counts too.
            Self::Gone => GONE - 1,
        }
    }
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
    let mut silence = |pid: i32, folder: &Path| {
        let length = match environment(folder, &mut buffer) {
            Ok(length) => length,
            Err(_) => match may_show(folder, true) {
                None => return Some(Why::Gone),
                Some(false) => return None,
                Some(true) => match of_another_thread(folder, &mut buffer) {
                    Some(length) => length,
                    None => return Some(Why::Closed),
                },
            },
        };
        let environ = &buffer[..length];
        if environ
            .split(|byte| *byte == 0)
            .any(|held| held == line.as_bytes())
        {
            found(pid, folder);
        }
        if !environ.is_empty() {
            return None;
        }
        match may_show(folder, false) {
            None => Some(Why::Gone),
            Some(false) => None,
            Some(true) => Some(empty_at(folder).map_or(Why::Changes, Why::EmptyAt)),
        }
    };
    let mut silent: Vec<_> = all
        .filter_map(|(pid, folder)| {
            let why = silence(pid, &folder)?;
            Some(Silent {
                pid,
                folder,
                why,
                same: 0,
            })
        })
        .collect();
    for _ in 0..LOOKS {
        if silent.is_empty() {
            return;
        }
        pause();
        silent.retain_mut(|one| {
            let Some(why) = silence(one.pid, &one.folder) else {
                return false;
            };
            one.same = if why == one.why { one.same + 1 } else { 0 };
            one.why = why;
            one.same < one.why.looks()
        });
    }
}

/// The whole environment of a process, by one read: when the process starts another
/// program between two, the second one gives nothing, and the lines behind are
/// missing. An error: it is gone or somebody else's, or [`Why::Closed`].
fn environment(folder: &Path, buffer: &mut Vec<u8>) -> std::io::Result<usize> {
    loop {
        let mut file = File::open(folder.join("environ"))?;
        // It can fail in the same moment, and is then looked at again.
        let length = file.read(buffer).unwrap_or(0);
        // Linux takes no more than 6 MB.
        if length < buffer.len() || length >= 8 << 20 {
            return Ok(length);
        }
        buffer.resize(2 * length, 0);
    }
}

/// The same, asked of the other threads: the first one can have ended, for good or
/// because another one is starting a program and waits for it.
fn of_another_thread(folder: &Path, buffer: &mut Vec<u8>) -> Option<usize> {
    let threads = std::fs::read_dir(folder.join("task")).ok()?;
    let mut lengths = threads
        .flatten()
        .filter_map(|thread| environment(&thread.path(), buffer).ok());
    lengths.find(|length| *length > 0)
}

/// Whether a process that shows no environment may show one in a moment. `own`:
/// only when it is this user's. None: there is no such process.
fn may_show(folder: &Path, own: bool) -> Option<bool> {
    let status = std::fs::read(folder.join("status")).ok()?;
    let status = String::from_utf8_lossy(&status);
    let first = |name: &str| {
        let value = status.lines().find_map(|line| line.strip_prefix(name))?;
        value.split_ascii_whitespace().next()?.parse::<u64>().ok()
    };
    // One that has ended has no memory any more, and the kernel's own threads have
    // none: each is one thread without. While another thread than the first starts a
    // program, the first one has ended too: then there are several, or none when it
    // is just being replaced.
    let lives = first("VmSize:").is_some() || first("Threads:") != Some(1);
    let user = u64::from(rustix::process::getuid().as_raw());
    Some(lives && (!own || first("Uid:") == Some(user)))
}

/// Where the environment of a process is, when there is nothing in it.
fn empty_at(folder: &Path) -> Option<String> {
    let stat = std::fs::read(folder.join("stat")).ok()?;
    let stat = String::from_utf8_lossy(&stat);
    // `env_start` and `env_end` are the 50th and 51st, the name in brackets the 2nd.
    let mut fields = stat.rsplit(')').next()?.split(' ');
    let (start, end) = (fields.nth(48)?, fields.next()?);
    (start != "0" && start == end).then(|| start.to_owned())
}

#[cfg(test)]
#[cfg(target_os = "linux")]
mod tests {
    use std::os::unix::process::CommandExt as _;
    use std::process::{Child, Command, Stdio};

    use super::*;

    const MARK: &str = "TALIA_TEST_MARK";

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

    /// Looks for `count` that `start` themselves anew for ever, each in the same
    /// process, with an environment of several KB, as an agent has it.
    fn all_are_found(kind: &str, count: usize, start: impl Fn() -> Command) {
        let line = format!("{MARK}={kind}-{}", std::process::id());
        let (name, mark) = line.split_once('=').unwrap();
        let start = |_| {
            let mut one = start();
            one.env_clear().env(name, mark);
            one.envs((0..60).map(|at| (format!("A{at}"), "x".repeat(64))));
            one.stdout(Stdio::null()).spawn().unwrap()
        };
        let running = Running((0..count).map(start).collect());
        for _ in 0..5 {
            let mut found = Vec::new();
            each(&line, |pid, _| found.push(pid));
            assert_eq!(sorted(found), sorted(running.pids()));
        }
    }

    #[test]
    fn a_process_is_found_also_while_it_changes_its_program() {
        // Until the test is gone.
        let again = r#"[ "$PPID" = "$1" ] && exec /bin/sh -c "$0" "$0" "$1""#;
        all_are_found("first", 40, || {
            let mut one = Command::new("/bin/sh");
            one.args(["-c", again, again, &std::process::id().to_string()]);
            one
        });
    }

    #[test]
    fn a_process_is_found_also_while_another_thread_changes_its_program() {
        all_are_found("thread", 20, || {
            let mut one = Command::new(std::env::current_exe().unwrap());
            one.args(["--exact", "marks::tests::starts_itself_anew"]);
            one
        });
    }

    /// Does so only when [`all_are_found`] started it, and until that is gone.
    #[test]
    fn starts_itself_anew() {
        let Some(mark) = std::env::var_os(MARK) else {
            return;
        };
        let parent = std::os::unix::process::parent_id().to_string();
        if mark.to_string_lossy().ends_with(&format!("-{parent}")) {
            let mut again = Command::new(std::env::current_exe().unwrap());
            again.args(std::env::args_os().skip(1));
            // From here it comes back only when that fails.
            let failed = std::thread::spawn(move || again.exec()).join().unwrap();
            panic!("{failed}");
        }
    }

    /// Its first thread has ended, and the others go on.
    #[test]
    fn a_process_whose_first_thread_has_ended_is_found() {
        // A folder as `/proc` has it then: the first thread shows nothing.
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let folder = std::env::temp_dir().join(format!("talia-threads-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("task/2")).unwrap();
        std::fs::write(folder.join("status"), status).unwrap();
        std::fs::write(folder.join("task/2/environ"), b"A=b\0C=d\0").unwrap();
        let mut found = Vec::new();
        let all = [(1, folder.clone())];
        look(
            "C=d",
            all.into_iter(),
            || panic!("waited"),
            |pid, _| found.push(pid),
        );
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(found, [1]);
    }

    /// The kernel can say for a moment that a process is not there.
    #[test]
    fn one_that_seems_to_be_gone_is_looked_at_again() {
        let folder = std::env::temp_dir().join(format!("talia-gone-{}", std::process::id()));
        let all = || [(1, folder.clone())].into_iter();
        let mut pauses = 0;
        look("A=b", all(), || pauses += 1, |_, _| panic!("found"));
        assert_eq!(pauses, GONE - 1);

        let mut found = Vec::new();
        let back = || {
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("environ"), b"A=b\0").unwrap();
        };
        look("A=b", all(), back, |pid, _| found.push(pid));
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(found, [1]);
    }

    /// A program that lets nobody look costs no more than one without an environment.
    #[test]
    fn one_that_may_never_be_read_is_given_up() {
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let folder = std::env::temp_dir().join(format!("talia-marks-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("status"), status).unwrap();
        // No file `environ` there: it cannot be opened.
        let all = [(1, folder.clone())];
        let mut pauses = 0;
        look(
            "A=b",
            all.into_iter(),
            || pauses += 1,
            |_, _| panic!("found"),
        );
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(pauses, SAME);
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
        each("LAST=mark", |pid, _| found.push(pid));
        assert_eq!(found, running.pids());
    }
}
