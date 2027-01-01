//! The processes of a Linux machine that carry a mark: a line in the environment
//! they were started with, which whatever they start has too. A Mac is asked
//! another way (`talia-mac`).

use std::fs::File;
use std::io::Read as _;
use std::ops::ControlFlow;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process};

/// Between two looks at those that show no environment.
const PAUSE: Duration = Duration::from_millis(1);
/// No look begins after this time, for all of them together. But each process gets
/// [`SAME`] looks, also where the machine is so busy that they take longer.
const LIMIT: Duration = Duration::from_secs(2);
/// After so many equal looks a process has none, and does not only make way for
/// another program.
const SAME: u32 = 20;
/// After so many looks in a row that find no process there, it has ended.
const GONE: u32 = 3;

/// A process that has the line.
pub struct Found<'a> {
    pid: Pid,
    folder: &'a Path,
    /// The process itself, whoever has its number later. None: the system gives
    /// no such handle (Linux before 5.3, and some sandboxes).
    handle: Option<OwnedFd>,
}

impl Found<'_> {
    pub fn pid(&self) -> Pid {
        self.pid
    }

    /// Its folder in `/proc`.
    pub fn folder(&self) -> &Path {
        self.folder
    }

    /// Sends it a signal. One that got its number meanwhile does not get it, where
    /// there is a handle.
    pub fn signal(&self, signal: Signal) -> std::io::Result<()> {
        if let Some(handle) = &self.handle {
            match send(handle, signal) {
                // A sandbox may allow the one and not the other.
                Err(Errno::NOSYS | Errno::PERM) => {}
                sent => return Ok(sent?),
            }
        }
        Ok(kill_process(self.pid, signal)?)
    }
}

/// An error: there is no such process.
#[cfg(target_os = "linux")]
fn handle(pid: Pid) -> Result<Option<OwnedFd>, Errno> {
    match rustix::process::pidfd_open(pid, rustix::process::PidfdFlags::empty()) {
        Ok(handle) => Ok(Some(handle)),
        Err(Errno::SRCH) => Err(Errno::SRCH),
        Err(_) => Ok(None),
    }
}

#[cfg(target_os = "linux")]
fn send(handle: &OwnedFd, signal: Signal) -> Result<(), Errno> {
    rustix::process::pidfd_send_signal(handle, signal)
}

#[cfg(not(target_os = "linux"))]
fn handle(_: Pid) -> Result<Option<OwnedFd>, Errno> {
    Ok(None)
}

#[cfg(not(target_os = "linux"))]
fn send(_: &OwnedFd, _: Signal) -> Result<(), Errno> {
    Err(Errno::NOSYS)
}

/// Calls `found` with every other process that has `line` in its environment, as
/// soon as it is known, until that breaks off. It reads `/proc` and can wait a
/// little, so it blocks.
///
/// The line is read once more when the handle is there, so the handle is of a
/// process that has it: not of one that got the number of an ended process.
pub fn each(line: &str, found: impl FnMut(&Found<'_>) -> ControlFlow<()>) {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return;
    };
    let all = entries.flatten().filter_map(|entry| {
        let pid: i32 = entry.file_name().to_str()?.parse().ok()?;
        Some((Pid::from_raw(pid)?, entry.path()))
    });
    let own = rustix::process::getpid();
    let all = all.filter(|(pid, _)| *pid != own);
    // Since the first pause: with many processes and a busy machine the way through
    // all of them alone can take that long.
    let mut begun = None;
    let pause = || {
        let begun = begun.get_or_insert_with(Instant::now);
        std::thread::sleep(PAUSE);
        begun.elapsed() < LIMIT
    };
    look(line, all, pause, found);
}

/// One that shows no environment: it has none, or is making way for another
/// program (`exec`), and then shows none for a moment.
struct Silent {
    pid: Pid,
    folder: PathBuf,
    why: Why,
    same: u32,
}

/// Why nothing is shown.
#[derive(PartialEq, Eq)]
enum Why {
    /// It is being made.
    Changes,
    /// There is nothing in it, and it is at this place.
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
    /// Whether so many equal looks are enough.
    fn is_sure(&self, same: u32) -> bool {
        match self {
            Self::Changes => false,
            Self::EmptyAt(_) | Self::Closed => same >= SAME,
            // The look before the first pause counts too.
            Self::Gone => same >= GONE - 1,
        }
    }
}

/// What a look at a process gave.
enum Look {
    /// It has the line or not, or never shows an environment.
    Known,
    Silent(Why),
    /// `found` broke off.
    Enough,
}

/// Those that show none are looked at again together, so that many of them cost no
/// more time than one. `pause` says whether there is time for more than [`SAME`]
/// looks.
fn look(
    line: &str,
    all: impl Iterator<Item = (Pid, PathBuf)>,
    pause: impl FnMut() -> bool,
    found: impl FnMut(&Found<'_>) -> ControlFlow<()>,
) {
    look_by(handle, line, all, pause, found);
}

/// The same, with what gives the handle of a process.
fn look_by(
    handle: impl Fn(Pid) -> Result<Option<OwnedFd>, Errno>,
    line: &str,
    all: impl Iterator<Item = (Pid, PathBuf)>,
    mut pause: impl FnMut() -> bool,
    mut found: impl FnMut(&Found<'_>) -> ControlFlow<()>,
) {
    let mut buffer = vec![0; 256 << 10];
    let mut carries = |folder: &Path| {
        let length = shown(folder, &mut buffer)?;
        let mut lines = buffer[..length].split(|byte| *byte == 0);
        Ok(lines.any(|held| held == line.as_bytes()))
    };
    let mut look_at = |pid: Pid, folder: &Path| {
        let mut read = carries(folder);
        if matches!(read, Ok(true)) {
            let Ok(handle) = handle(pid) else {
                return Look::Silent(Why::Gone);
            };
            read = carries(folder);
            if matches!(read, Ok(true)) {
                let one = Found {
                    pid,
                    folder,
                    handle,
                };
                return match found(&one) {
                    ControlFlow::Continue(()) => Look::Known,
                    ControlFlow::Break(()) => Look::Enough,
                };
            }
        }
        match read {
            Ok(_) | Err(None) => Look::Known,
            Err(Some(why)) => Look::Silent(why),
        }
    };
    let mut silent = Vec::new();
    for (pid, folder) in all {
        match look_at(pid, &folder) {
            Look::Known => {}
            Look::Enough => return,
            Look::Silent(why) => silent.push(Silent {
                pid,
                folder,
                why,
                same: 0,
            }),
        }
    }
    let mut looks = 0;
    while !silent.is_empty() {
        let has_time = pause();
        if !has_time && looks >= SAME {
            return;
        }
        looks += 1;
        let mut left = Vec::with_capacity(silent.len());
        for mut one in silent {
            let why = match look_at(one.pid, &one.folder) {
                Look::Known => continue,
                Look::Enough => return,
                Look::Silent(why) => why,
            };
            one.same = if why == one.why { one.same + 1 } else { 0 };
            one.why = why;
            if !one.why.is_sure(one.same) {
                left.push(one);
            }
        }
        silent = left;
    }
}

/// How much of the buffer the environment of a process takes, which is never
/// nothing. An error: why it shows none, or that it never shows one.
fn shown(folder: &Path, buffer: &mut Vec<u8>) -> Result<usize, Option<Why>> {
    let read = environment(folder, buffer);
    if let Ok(length @ 1..) = read {
        return Ok(length);
    }
    match may_show(folder, read.is_err()) {
        None => return Err(Some(Why::Gone)),
        Some(false) => return Err(None),
        Some(true) => {}
    }
    // Also when it could be read: where the first thread has ended, some systems
    // refuse that and others give nothing.
    if let Some(length) = of_another_thread(folder, buffer) {
        return Ok(length);
    }
    Err(Some(match read {
        Err(_) => Why::Closed,
        Ok(_) => empty_at(folder).map_or(Why::Changes, Why::EmptyAt),
    }))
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

/// Where the environment of a process is, when there is nothing in it. While the
/// process starts another program it is for a moment the same to look at, and can
/// get no turn in it for long. Where the code begins is noted only after that.
fn empty_at(folder: &Path) -> Option<String> {
    let stat = std::fs::read(folder.join("stat")).ok()?;
    let stat = String::from_utf8_lossy(&stat);
    // `startcode`, `env_start` and `env_end` are the 26th, 50th and 51st, and the name
    // in brackets is the 2nd. The space behind that makes an empty one before the 3rd.
    let mut fields = stat.rsplit(')').next()?.split(' ');
    let (code, start, end) = (fields.nth(24)?, fields.nth(23)?, fields.next()?);
    (code != "0" && start != "0" && start == end).then(|| start.to_owned())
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

    fn raw(one: &Found<'_>) -> i32 {
        one.pid().as_raw_nonzero().get()
    }

    /// One that only has a folder. The number is of a process that is there.
    fn made_up(folder: &Path) -> std::iter::Once<(Pid, PathBuf)> {
        std::iter::once((rustix::process::getpid(), folder.to_owned()))
    }

    fn nobody(_: &Found<'_>) -> ControlFlow<()> {
        panic!("found")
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
            each(&line, |one| {
                found.push(raw(one));
                ControlFlow::Continue(())
            });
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
        let line = format!("{MARK}=ended-{}", std::process::id());
        let (name, mark) = line.split_once('=').unwrap();
        let ends = "import ctypes, threading, time\n\
                    threading.Thread(target=time.sleep, args=(600,)).start()\n\
                    ctypes.CDLL(None).pthread_exit(None)";
        let mut one = Command::new("python3");
        one.args(["-c", ends]).env(name, mark);
        let mut running = Running(vec![one.spawn().unwrap()]);
        let status = format!("/proc/{}/status", running.pids()[0]);
        let has_ended = || {
            let status = std::fs::read_to_string(&status).unwrap();
            status.contains("State:\tZ") && status.contains("Threads:\t2")
        };
        while !has_ended() {
            assert!(running.0[0].try_wait().unwrap().is_none(), "no python3");
            std::thread::yield_now();
        }
        let mut found = Vec::new();
        each(&line, |one| {
            found.push(raw(one));
            one.signal(Signal::KILL).unwrap();
            ControlFlow::Continue(())
        });
        assert_eq!(found, running.pids());
    }

    /// Some systems let the environment of such a process be opened, and give
    /// nothing. Not each system does, so this is only a folder.
    #[test]
    fn the_other_threads_are_asked_too_when_the_first_one_gives_nothing() {
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let folder = std::env::temp_dir().join(format!("talia-threads-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("task/2")).unwrap();
        std::fs::write(folder.join("status"), status).unwrap();
        std::fs::write(folder.join("environ"), b"").unwrap();
        std::fs::write(folder.join("task/2/environ"), b"A=b\0C=d\0").unwrap();
        let mut found = 0;
        look(
            "C=d",
            made_up(&folder),
            || panic!("waited"),
            |_| {
                found += 1;
                ControlFlow::Continue(())
            },
        );
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(found, 1);
    }

    #[test]
    fn a_signal_goes_to_the_process_that_was_found_and_to_no_other() {
        let start = |at| {
            let mut one = Command::new("/bin/sleep");
            one.arg("600").env(MARK, format!("{at}-signal"));
            one.spawn().unwrap()
        };
        let mut running = Running((0..2).map(start).collect());
        let line = format!("{MARK}=0-signal");
        let pids = running.pids();
        let [first, second] = [pids[0], pids[1]].map(|pid| Pid::from_raw(pid).unwrap());
        let folder = PathBuf::from(format!("/proc/{}", pids[0]));
        let all = [(first, folder)];
        let mut ended = 0;
        look(
            &line,
            all.into_iter(),
            || true,
            |one| {
                one.signal(Signal::KILL).unwrap();
                running.0[0].wait().unwrap();
                // As if the second one had the number of the first now.
                if let Some(handle) = &one.handle {
                    let next = Found {
                        pid: second,
                        folder: one.folder,
                        handle: Some(handle.try_clone().unwrap()),
                    };
                    assert!(next.signal(Signal::KILL).is_err());
                }
                ended += 1;
                ControlFlow::Break(())
            },
        );
        assert_eq!(ended, 1);
        // The one that ends it is this one and no other.
        kill_process(second, Signal::TERM).unwrap();
        let ended = running.0[1].wait().unwrap();
        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&ended),
            Some(15)
        );
    }

    /// Another process can get the number before there is a handle.
    #[test]
    fn a_process_is_found_only_when_it_has_the_line_with_the_handle_in_hand() {
        let folder = std::env::temp_dir().join(format!("talia-second-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let environ = folder.join("environ");
        std::fs::write(&environ, b"A=b\0").unwrap();
        let another = |pid| {
            std::fs::write(&environ, b"C=d\0").unwrap();
            handle(pid)
        };
        look_by(another, "A=b", made_up(&folder), || true, nobody);
        assert_eq!(std::fs::read(&environ).unwrap(), b"C=d\0", "it was asked");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// The kernel notes where the environment begins before it goes through it, and
    /// where the code begins after that.
    #[test]
    fn an_environment_that_is_just_being_made_is_not_an_empty_one() {
        let folder = std::env::temp_dir().join(format!("talia-made-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let empty = |code: &str, start: &str, end: &str| {
            let mut fields: Vec<String> = (1..=52).map(|at| at.to_string()).collect();
            fields[1] = "(a) name)".to_owned();
            for (at, value) in [(26, code), (50, start), (51, end)] {
                fields[at - 1] = value.to_owned();
            }
            std::fs::write(folder.join("stat"), fields.join(" ")).unwrap();
            empty_at(&folder)
        };
        assert_eq!(empty("7", "9", "9").as_deref(), Some("9"));
        assert_eq!(empty("0", "9", "9"), None);
        assert_eq!(empty("7", "9", "10"), None);
        assert_eq!(empty("7", "0", "0"), None);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn nothing_more_is_looked_at_once_it_is_enough() {
        let folder = std::env::temp_dir().join(format!("talia-enough-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("environ"), b"A=b\0").unwrap();
        let mut found = 0;
        look(
            "A=b",
            made_up(&folder).chain(made_up(&folder)),
            || panic!("waited"),
            |_| {
                found += 1;
                ControlFlow::Break(())
            },
        );
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(found, 1);
    }

    /// One that changes its program for ever is given up when the time is over, but
    /// not before it was looked at often enough.
    #[test]
    fn there_is_an_end_to_the_looks() {
        let folder = std::env::temp_dir().join(format!("talia-time-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        std::fs::write(folder.join("status"), status).unwrap();
        // No file `stat`: where its environment is cannot be told.
        std::fs::write(folder.join("environ"), b"").unwrap();
        for (time, looks) in [(0, SAME + 1), (3000, 3000)] {
            let mut pauses = 0;
            let pause = || {
                pauses += 1;
                pauses < time
            };
            look("A=b", made_up(&folder), pause, nobody);
            assert_eq!(pauses, looks);
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// The kernel can say for a moment that a process is not there.
    #[test]
    fn one_that_seems_to_be_gone_is_looked_at_again() {
        let folder = std::env::temp_dir().join(format!("talia-gone-{}", std::process::id()));
        let mut pauses = 0;
        let pause = || {
            pauses += 1;
            true
        };
        look("A=b", made_up(&folder), pause, nobody);
        assert_eq!(pauses, GONE - 1);

        let mut found = 0;
        let back = || {
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("environ"), b"A=b\0").unwrap();
            true
        };
        look("A=b", made_up(&folder), back, |_| {
            found += 1;
            ControlFlow::Continue(())
        });
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(found, 1);
    }

    /// A program that lets nobody look costs no more than one without an environment.
    #[test]
    fn one_that_may_never_be_read_is_given_up() {
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let folder = std::env::temp_dir().join(format!("talia-marks-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("status"), status).unwrap();
        // No file `environ` there: it cannot be opened.
        let mut pauses = 0;
        let pause = || {
            pauses += 1;
            true
        };
        look("A=b", made_up(&folder), pause, nobody);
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
            .map(|pid| {
                let folder = PathBuf::from(format!("/proc/{pid}"));
                (Pid::from_raw(pid).unwrap(), folder)
            })
            .collect();
        // Each is `sleep` by now.
        while all.iter().any(|(_, folder)| empty_at(folder).is_none()) {
            std::thread::yield_now();
        }
        let mut pauses = 0;
        let pause = || {
            pauses += 1;
            true
        };
        look("A=b", all.into_iter(), pause, nobody);
        assert_eq!(pauses, SAME);
    }

    #[test]
    fn a_large_environment_is_read_whole() {
        // Another copy of the tests may run beside this one.
        let mark = format!("mark-{}", std::process::id());
        let mut one = Command::new("/bin/sleep");
        one.arg("600").env_clear();
        one.envs((0..6).map(|at| (format!("A{at}"), "x".repeat(100 << 10))));
        let running = Running(vec![one.env("LAST", &mark).spawn().unwrap()]);
        let mut found = Vec::new();
        each(&format!("LAST={mark}"), |one| {
            found.push(raw(one));
            ControlFlow::Continue(())
        });
        assert_eq!(found, running.pids());
    }
}
