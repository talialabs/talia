//! What a worktree has that nobody could get back, and who works in it.
//!
//! Upstream removes a worktree with all that is in it once the user says yes
//! to "Delete the worktree too?". That question does not say what is lost, and
//! here a second server may work on the same machine, so talia looks first.
//!
//! [`what_would_be_lost_beside`] is the one answer to "can something here be lost?":
//! for the removal after that question, and for the storage cleanup. Whatever
//! else can hold work belongs in there, not in one of the two. Both ask it
//! through [`what_would_be_lost_with_submodules`], which looks into the
//! submodules of a worktree where the first can only say that there are some.

use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use talia_git::{CountToo, GitDriver, SubmoduleWork, UnsavedWork};
use talia_mac::{Folder, Process};
use talia_prims::Clock;

use crate::measure::{Keep, measure_beside};

/// An agent or a terminal that was told to end is given ten seconds.
const LOOKS: u32 = 50;
const PAUSE: Duration = Duration::from_millis(200);

/// They hide their current folder and are in every session. It is `/`.
const SESSION_PROGRAMS: [&str; 5] = [
    "systemd",
    "(sd-pam)",
    "gpg-agent",
    "ssh-agent",
    "gnome-keyring-d",
];
/// OpenSSH's part of a session that runs as the user; the second since 9.8.
const SSH_SERVERS: [&str; 2] = ["sshd", "sshd-session"];
/// The system tells its own start only in seconds, and clocks are set.
const START_IS_ABOUT: Duration = Duration::from_secs(60);

/// A program whose current folder is in a worktree.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Program {
    pub name: String,
    pub pid: u32,
    /// The system does not say where it works, so it may be there.
    pub is_hidden: bool,
}

/// A field of `/proc/<pid>/stat`, counted from the one after the name, which
/// can have spaces.
fn stat(process: &Path, field: usize) -> Option<u64> {
    let stat = std::fs::read_to_string(process.join("stat")).ok()?;
    let mut fields = stat.rsplit_once(')')?.1.split_whitespace();
    fields.nth(field)?.parse().ok()
}

/// Its start is counted from the system's, in hundredths of a second.
fn started_at(proc: &Path, process: &Path) -> Option<SystemTime> {
    let since_boot = Duration::from_millis(stat(process, 19)?.checked_mul(10)?);
    let system = std::fs::read_to_string(proc.join("stat")).ok()?;
    let boot = system.lines().find_map(|line| line.strip_prefix("btime "));
    let boot = Duration::from_secs(boot?.trim().parse().ok()?);
    SystemTime::UNIX_EPOCH.checked_add(boot + since_boot)
}

fn name_of(process: &Path) -> String {
    let name = std::fs::read_to_string(process.join("comm")).unwrap_or_default();
    name.trim_end().to_owned()
}

/// The part of an ssh session that runs as the user. It hides its folder, which
/// is `/`, and what it starts shows its own. A name proves nothing, so its
/// parent has to be root's part of the session, which no user can start.
fn is_ssh_session(proc: &Path, process: &Path) -> bool {
    let is_ssh = |process: &Path| SSH_SERVERS.contains(&name_of(process).as_str());
    let Some(parent) = stat(process, 1).filter(|_| is_ssh(process)) else {
        return false;
    };
    let parent = proc.join(parent.to_string());
    let status = std::fs::read_to_string(parent.join("status")).unwrap_or_default();
    let mut users = status.lines().filter_map(|line| line.strip_prefix("Uid:"));
    let is_root = |users: &str| users.split_whitespace().eq(["0"; 4]);
    is_ssh(&parent) && users.next().is_some_and(is_root)
}

/// Whether a program that hides its folder may be in this one. With every one
/// of them in the way nothing would ever go: each session has some, and so has
/// whatever runs under another group (`sg docker`). A program starts where its
/// parent works, so the closest one that shows its folder answers, unless a
/// command on the way names this folder. Without such a parent it may be here,
/// except if it is older than the folder.
fn may_hide_in(proc: &Path, process: &Path, folder: &Path) -> bool {
    if SESSION_PROGRAMS.contains(&name_of(process).as_str()) || is_ssh_session(proc, process) {
        return false;
    }
    let made = match std::fs::metadata(folder) {
        Ok(found) => found.created().ok(),
        Err(error) if error.kind() == ErrorKind::NotFound => return false,
        Err(_) => None,
    };
    let mut at = process.to_owned();
    loop {
        let command = std::fs::read(at.join("cmdline")).unwrap_or_default();
        if contains(&command, folder.as_os_str().as_bytes()) {
            return true;
        }
        match stat(&at, 1) {
            Some(parent) if parent > 1 => at = proc.join(parent.to_string()),
            _ => break,
        }
        // The files of a session (`sshfs`, editors): it starts in the user's
        // home, or where its command says.
        if name_of(process) == "sftp-server" && is_ssh_session(proc, &at) {
            return false;
        }
        if std::fs::read_link(at.join("cwd")).is_ok() {
            // Were it in the folder, it would have been found itself.
            return false;
        }
    }
    match (made, started_at(proc, process)) {
        (Some(made), Some(started)) => started + START_IS_ABOUT >= made,
        _ => true,
    }
}

fn contains(text: &[u8], part: &[u8]) -> bool {
    text.windows(part.len()).any(|window| window == part)
}

/// Whoever started it: agents of another server, the user's own terminals.
/// This is Linux; see [`program_on_mac`]. `proc` is `/proc`. Programs of
/// other users always hide their folder and do not count.
fn program_in(proc: &Path, folder: &Path) -> Option<Program> {
    let own = std::fs::metadata(proc.join("self")).ok()?.uid();
    let mut hidden = Vec::new();
    for process in std::fs::read_dir(proc).ok()?.flatten() {
        let Some(pid) = process.file_name().to_str().and_then(|it| it.parse().ok()) else {
            continue;
        };
        let process = process.path();
        match std::fs::read_link(process.join("cwd")) {
            Ok(works_in) if works_in.starts_with(folder) => {
                let (name, is_hidden) = (name_of(&process), false);
                return Some(Program {
                    name,
                    pid,
                    is_hidden,
                });
            }
            Ok(_) => {}
            // It ended.
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => {
                let is_own = std::fs::metadata(&process).is_ok_and(|it| it.uid() == own);
                hidden.extend(is_own.then_some((pid, process)));
            }
        }
    }
    hidden.into_iter().find_map(|(pid, process)| {
        let (name, is_hidden) = (name_of(&process), true);
        let counts = may_hide_in(proc, &process, folder) && process.exists();
        counts.then_some(Program {
            name,
            pid,
            is_hidden,
        })
    })
}

/// The processes of a Mac, as [`talia_mac`] has them.
struct Table {
    all: Vec<Process>,
    /// Of this user's.
    folders: HashMap<i32, Folder>,
}

/// [`program_in`] by what a Mac says. It tells the folder of every process of
/// the same user, so one whose folder it does not tell may work here: the rules
/// by which Linux's hidden processes are let pass are not for it.
fn program_in_table(table: &Table, folder: &Path) -> Option<Program> {
    let program = |process: &Process, is_hidden| Program {
        name: process.name.clone(),
        pid: process.pid.unsigned_abs(),
        is_hidden,
    };
    let mut hidden = None;
    for process in &table.all {
        match table.folders.get(&process.pid) {
            Some(Folder::In(works_in)) => match talia_mac::is_within(works_in, folder) {
                Some(true) => return Some(program(process, false)),
                Some(false) => {}
                None => hidden = hidden.or(Some(process)),
            },
            Some(Folder::Unknown) => hidden = hidden.or(Some(process)),
            Some(Folder::Gone) | None => {}
        }
    }
    hidden.map(|process| program(process, true))
}

/// A process that has ended since the list was made has no folder to tell, and
/// on a busy machine there is mostly one. `None` when that cannot be told.
fn ended_meanwhile(folders: &mut HashMap<i32, Folder>) -> Option<()> {
    let unknown = |it: &Folder| *it == Folder::Unknown;
    if !folders.values().any(unknown) {
        return Some(());
    }
    let now = talia_mac::processes()?;
    let alive: HashSet<i32> = { now.iter().filter(|it| !it.zombie) }
        .map(|it| it.pid)
        .collect();
    for (pid, folder) in folders {
        if unknown(folder) && !alive.contains(pid) {
            *folder = Folder::Gone;
        }
    }
    Some(())
}

/// `None` when a Mac does not let it be told.
fn program_on_mac(folder: &Path) -> Option<Option<Program>> {
    let all = talia_mac::processes()?;
    let own = i32::try_from(std::process::id()).ok()?;
    let user = all.iter().find(|process| process.pid == own)?.user;
    let mine: Vec<i32> = all
        .iter()
        .filter(|process| process.user == user && !process.zombie)
        .map(|process| process.pid)
        .collect();
    let mut folders = talia_mac::folders(&mine);
    ended_meanwhile(&mut folders)?;
    // Its own folder is one that a Mac surely tells.
    if !matches!(folders.get(&own), Some(Folder::In(_))) {
        return None;
    }
    let table = Table { all, folders };
    Some(program_in_table(&table, folder))
}

/// Where the running programs are looked up: what the system says, or a folder
/// laid out as `/proc` is, which only tests have.
#[derive(Clone, Debug, Default)]
pub(crate) struct Processes(pub Option<PathBuf>);

impl Processes {
    /// `None` on a Mac, which is asked in another way.
    fn proc(&self) -> Option<&Path> {
        let system = (!cfg!(target_os = "macos")).then_some(Path::new("/proc"));
        self.0.as_deref().or(system)
    }

    /// A program that works in the folder, or `None` when this system does not
    /// let it be told. `folder` is its real path.
    fn look_at(&self, folder: &Path) -> Option<Option<Program>> {
        let Some(proc) = self.proc() else {
            return program_on_mac(folder);
        };
        let can_tell = std::fs::read_link(proc.join("self/cwd")).is_ok();
        can_tell.then(|| program_in(proc, folder))
    }
}

/// Why nothing may go from the folder by itself: a program works in it, or that
/// cannot be known on this system. `folder` is its real path.
pub(crate) async fn occupied(processes: &Processes, folder: &Path) -> Option<String> {
    let (processes, folder) = (processes.clone(), folder.to_owned());
    let looked = tokio::task::spawn_blocking(move || processes.look_at(&folder));
    match looked.await {
        Ok(Some(None)) => None,
        Ok(Some(Some(Program {
            name,
            pid,
            is_hidden,
        }))) => Some(if is_hidden {
            format!("cannot tell whether `{name}` (process {pid}) runs in it")
        } else {
            format!("`{name}` (process {pid}) runs in it")
        }),
        Ok(None) | Err(_) => Some("cannot tell whether a program runs in it".to_owned()),
    }
}

/// What the user's own removal waits for. On Linux a `/proc` that does not
/// answer holds nothing back; a Mac has to say that nothing is there.
async fn look(processes: &Processes, folder: &Path) -> Result<Option<Program>, ()> {
    let (processes, folder) = (processes.clone(), folder.to_owned());
    let found = tokio::task::spawn_blocking(move || match processes.proc() {
        None => program_on_mac(&folder).ok_or(()),
        Some(proc) => Ok(program_in(proc, &folder)),
    });
    // A look that did not end has seen nothing, which to a Mac is not "nobody".
    let lost = match cfg!(target_os = "macos") {
        true => Err(()),
        false => Ok(None),
    };
    found.await.unwrap_or(lost)
}

/// What a worktree has that would go with it.
#[derive(Debug)]
pub(crate) enum Loss {
    Work(UnsavedWork),
    /// Why its submodules cannot go, when they were looked into, and the one
    /// that keeps it, when it is one of them.
    Submodule(String, Option<String>),
    Folder(Keep),
    /// That could not be found out.
    Unknown(talia_git::Error),
}

/// How many bytes removing the worktree frees, if nothing is lost with it.
/// Ignored files count as nothing, except repositories. `worktree` is its real
/// path. Programs that run in it are another question: [`occupied`]. The caller
/// asks about the checkouts at `nested`, paths below `worktree`, themselves.
pub(crate) async fn what_would_be_lost_beside(
    git: &GitDriver,
    worktree: &Path,
    nested: &[PathBuf],
) -> Result<u64, Loss> {
    let named: Vec<String> = nested
        .iter()
        .map(|it| it.to_string_lossy().into_owned())
        .collect();
    let unsaved = git.unsaved_work_beside(worktree, &named).await;
    if let Some(work) = unsaved.map_err(Loss::Unknown)? {
        return Err(Loss::Work(work));
    }
    let beside: Vec<PathBuf> = nested.iter().map(|it| worktree.join(it)).collect();
    in_the_folder(worktree, &beside, &[]).await
}

async fn in_the_folder(
    worktree: &Path,
    beside: &[PathBuf],
    submodules: &[PathBuf],
) -> Result<u64, Loss> {
    let measured = measure_beside(worktree, beside, submodules).await;
    match measured.keep {
        Some(keep) => Err(Loss::Folder(keep)),
        None => Ok(measured.bytes),
    }
}

/// [`what_would_be_lost_beside`] where submodules may go that have nothing of
/// their own by this `count`.
pub(crate) async fn what_would_be_lost_with_submodules(
    git: &GitDriver,
    worktree: &Path,
    count: CountToo,
) -> Result<u64, Loss> {
    match what_would_be_lost_beside(git, worktree, &[]).await {
        Err(Loss::Work(UnsavedWork::Submodule)) => {}
        known => return known,
    }
    match git.submodules_named(worktree, count).await {
        (SubmoduleWork::Clean(all), _) => in_the_folder(worktree, &[], &all).await,
        (SubmoduleWork::Keep(reason), of) => Err(Loss::Submodule(reason, of)),
    }
}

/// Waits for programs in the worktree to end, which an agent that was just
/// stopped still does. `worktree` is its real path.
pub(crate) async fn program_to_wait_for(
    clock: &dyn Clock,
    processes: &Processes,
    worktree: &Path,
) -> Option<String> {
    let mut looks = 1;
    loop {
        let Ok(found) = look(processes, worktree).await else {
            return Some("Could not check whether a program runs in the worktree.".to_owned());
        };
        let Program {
            name,
            pid,
            is_hidden,
        } = found?;
        if looks == LOOKS {
            return Some(if is_hidden {
                format!("Could not check whether `{name}` (process {pid}) runs in the worktree.")
            } else {
                format!("`{name}` (process {pid}) still runs in the worktree.")
            });
        }
        looks += 1;
        clock.sleep(PAUSE).await;
    }
}

/// What counts in submodules when somebody asks for the removal. Ignored files
/// go with the folder, as the worktree's own do. No thread is left whose undo
/// would read a snapshot; what an undo that did not work still keeps of the
/// person's files counts all the same. And a commit that the main checkout has
/// is not lost: the cleanup, which nobody asked for, is stricter there.
pub(crate) const ASKED: CountToo = CountToo {
    ignored: false,
    snapshots: false,
    main_keeps: true,
};

/// A folder that is no linked worktree is left to git, which refuses it.
async fn is_left_to_git(worktree: &Path) -> bool {
    match tokio::fs::symlink_metadata(worktree.join(".git")).await {
        Ok(git) => git.is_dir(),
        Err(error) => error.kind() == ErrorKind::NotFound,
    }
}

/// What would be lost with the worktree, as the user is told, or `None`. One
/// with changes is left to git, which refuses it, unless somebody asked to
/// `force`. With `force` submodules may go that have nothing of their own, and
/// without it they keep the worktree, as upstream.
pub(crate) async fn reason_to_keep(
    git: &GitDriver,
    worktree: &Path,
    force: bool,
) -> Option<String> {
    if !force {
        return reason_to_keep_beside(git, worktree, force, &[]).await;
    }
    if is_left_to_git(worktree).await {
        return None;
    }
    if let Some(why) = crate::half::held(git, worktree).await {
        return Some(why);
    }
    let lost = what_would_be_lost_with_submodules(git, worktree, ASKED).await;
    let mut lost = lost.err()?;
    // Changes and new files in a submodule show in the worktree's status too:
    // then it is said whose they are.
    if matches!(lost, Loss::Work(UnsavedWork::Changes { .. }))
        && let (SubmoduleWork::Keep(reason), Some(of)) = git.submodules_named(worktree, ASKED).await
    {
        lost = Loss::Submodule(reason, Some(of));
    }
    said(lost, force)
}

/// [`reason_to_keep`] without what is at `nested`, paths below `worktree`, and
/// with every submodule that is checked out keeping it.
pub(crate) async fn reason_to_keep_beside(
    git: &GitDriver,
    worktree: &Path,
    force: bool,
    nested: &[PathBuf],
) -> Option<String> {
    if is_left_to_git(worktree).await {
        return None;
    }
    // git removes no locked worktree with the command of the sentence below.
    if let Some(why) = crate::half::held(git, worktree).await {
        return Some(why);
    }
    let lost = what_would_be_lost_beside(git, worktree, nested).await;
    said(lost.err()?, force)
}

fn said(lost: Loss, force: bool) -> Option<String> {
    let lost = match lost {
        Loss::Unknown(error) => {
            return Some(format!(
                "Could not check what would be lost with the worktree. {error}"
            ));
        }
        Loss::Folder(Keep::NotInspected) => {
            return Some("The worktree could not be fully inspected, so it stays.".to_owned());
        }
        Loss::Submodule(reason, of) => {
            let of = of.map(|of| format!("`{of}`: ")).unwrap_or_default();
            format!("a submodule that cannot go with it ({of}{reason})")
        }
        Loss::Folder(Keep::Repository) => "another repository or worktree inside it".to_owned(),
        Loss::Work(UnsavedWork::Changes { .. }) if !force => return None,
        Loss::Work(work) => match work {
            UnsavedWork::IndexLocked => {
                "a git command that is not finished (its `index.lock` is there)".to_owned()
            }
            UnsavedWork::HalfDone => {
                "a merge, rebase, cherry-pick, revert or bisect that is not finished".to_owned()
            }
            UnsavedWork::Changes { unreachable: 0, .. } => {
                "changes that are not committed".to_owned()
            }
            UnsavedWork::Changes { unreachable, .. } => {
                format!(
                    "changes that are not committed, and {}",
                    commits(unreachable)
                )
            }
            UnsavedWork::Commits(count) => commits(count),
            UnsavedWork::LeftBehind(count) => {
                format!("{}, only in `git reflog`", commits(count))
            }
            UnsavedWork::Unchecked(file) => {
                format!("a file whose changes git was told to ignore ({file})")
            }
            UnsavedWork::Submodule => "a submodule that is checked out".to_owned(),
            UnsavedWork::InSubmodule(folder) => {
                format!("files in the folder of a submodule ({folder})")
            }
        },
    };
    Some(format!(
        "The worktree has {lost}. If you do not need that, remove it with \
         `git worktree remove --force`."
    ))
}

fn commits(count: u64) -> String {
    match count {
        1 => "1 commit that is on no branch".to_owned(),
        count => format!("{count} commits that are on no branch"),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    /// A `/proc` beside a worktree.
    struct Machine {
        root: tempfile::TempDir,
        worktree: PathBuf,
        made: u64,
    }

    const UPTIME: u64 = 1_000_000;

    fn machine() -> Machine {
        let root = tempfile::tempdir().expect("a folder");
        let worktree = root.path().join("worktree");
        std::fs::create_dir(&worktree).expect("a worktree");
        std::fs::create_dir_all(root.path().join("proc/self")).expect("self");
        let made = std::fs::metadata(&worktree).and_then(|it| it.created());
        let made = made.expect("a time").duration_since(SystemTime::UNIX_EPOCH);
        let made = made.expect("after 1970").as_secs();
        let stat = format!("cpu 1 2\nbtime {}\nprocesses 3\n", made - UPTIME);
        std::fs::write(root.path().join("proc/stat"), stat).expect("written");
        Machine {
            root,
            worktree,
            made: UPTIME,
        }
    }

    impl Machine {
        /// Without `cwd` it is a file and no link: like one that may not be
        /// read, that answers with another error than "not there".
        fn run(&self, (pid, parent): (u32, u32), name: &str, after: i64, cwd: Option<&str>) {
            let process = self.root.path().join("proc").join(pid.to_string());
            std::fs::create_dir(&process).expect("a program");
            let ticks = self.made.saturating_add_signed(after) * 100;
            let zeros = "0 ".repeat(17);
            let write = |file: &str, text: String| {
                std::fs::write(process.join(file), text).expect("written");
            };
            write("comm", format!("{name}\n"));
            write("cmdline", format!("{name}\0--flag\0"));
            write(
                "stat",
                format!("{pid} ({name}) S {parent} {zeros}{ticks} 0\n"),
            );
            match cwd {
                None => write("cwd", String::new()),
                Some(cwd) => {
                    let cwd = self.root.path().join(cwd);
                    std::os::unix::fs::symlink(cwd, process.join("cwd")).expect("a link");
                }
            }
        }

        fn found(&self) -> Option<(u32, bool)> {
            let proc = self.root.path().join("proc");
            program_in(&proc, &self.worktree).map(|it| (it.pid, it.is_hidden))
        }
    }

    #[test]
    fn a_program_that_hides_its_folder_may_be_in_it() {
        let machine = machine();
        machine.run((7, 1), "a (b) c", 5, None);
        assert_eq!(machine.found(), Some((7, true)));
        // One that is seen there says more.
        machine.run((8, 1), "vim", 5, Some("worktree/src"));
        assert_eq!(machine.found(), Some((8, false)));
    }

    #[test]
    fn not_if_it_is_older_or_in_every_session() {
        let machine = machine();
        machine.run((7, 1), "node", -3600, None);
        for (pid, name) in (10..).zip(SESSION_PROGRAMS) {
            machine.run((pid, 1), name, 5, None);
        }
        assert_eq!(machine.found(), None);
        std::fs::remove_dir(&machine.worktree).expect("removed");
        machine.run((8, 1), "node", 5, None);
        assert_eq!(machine.found(), None);
    }

    #[test]
    fn an_ssh_session_keeps_no_worktree() {
        // The part of `user` with this name, and the hidden one that it started.
        let session = |user: u32, parent: &str, name: &str| {
            let machine = machine();
            machine.run((7, 1), parent, 5, None);
            machine.run((8, 7), name, 5, None);
            let root = machine.root.path().join("proc/7");
            let status = format!("Name:\t{parent}\nUid:\t{user}\t{user}\t{user}\t{user}\n");
            std::fs::write(root.join("status"), status).expect("written");
            // Others' programs are skipped, which here only a missing folder is.
            std::fs::remove_file(root.join("cwd")).expect("removed");
            machine
        };
        let found = |user, parent, name| session(user, parent, name).found();
        for name in SSH_SERVERS {
            assert_eq!(found(0, name, name), None);
            // A name alone proves nothing.
            assert_eq!(found(1000, name, name), Some((8, true)));
            assert_eq!(found(0, "cron", name), Some((8, true)));
            assert_eq!(found(0, name, "node"), Some((8, true)));

            let machine = session(0, name, name);
            machine.run((9, 8), "sftp-server", 5, None);
            assert_eq!(machine.found(), None);
            machine.run((10, 8), "node", 5, None);
            assert_eq!(machine.found(), Some((10, true)));
        }
        assert_eq!(found(0, "sshd", "sftp-server"), Some((8, true)));
    }

    /// Its pid and parent, its name, how many seconds after the worktree it
    /// started, and its folder beside the worktree when that is told.
    type Shown = (i32, i32, &'static str, i64, Option<&'static str>);

    /// A Mac's processes beside a worktree, all of one user.
    fn table(worktree: &Path, made: SystemTime) -> impl Fn(&[Shown]) -> Table {
        let root = worktree.parent().expect("above").to_owned();
        move |programs| {
            let mut table = Table {
                all: Vec::new(),
                folders: HashMap::new(),
            };
            for &(pid, parent, name, after, cwd) in programs {
                let shift = Duration::from_secs(after.unsigned_abs());
                let started = if after < 0 {
                    made - shift
                } else {
                    made + shift
                };
                table.all.push(Process {
                    pid,
                    parent,
                    user: 501,
                    group: pid,
                    zombie: false,
                    started: Some(started),
                    name: name.to_owned(),
                });
                let folder = match cwd {
                    Some(cwd) => Folder::In(root.join(cwd)),
                    None => Folder::Unknown,
                };
                table.folders.insert(pid, folder);
            }
            table
        }
    }

    #[test]
    fn on_a_mac_a_folder_that_is_not_told_keeps_it() {
        let folder = tempfile::tempdir().expect("a folder");
        let worktree = folder.path().join("worktree");
        std::fs::create_dir(&worktree).expect("a worktree");
        let made = std::fs::metadata(&worktree).and_then(|it| it.created());
        let table = table(&worktree, made.expect("a time"));
        let found = |programs: &[Shown]| {
            program_in_table(&table(programs), &worktree).map(|it| (it.pid, it.is_hidden))
        };
        // Seen there; seen elsewhere. One that is seen there is the one named.
        let seen = [
            (7, 1, "a b", 5, None),
            (8, 1, "vim", 5, Some("worktree/src")),
        ];
        assert_eq!(found(&seen), Some((8, false)));
        assert_eq!(found(&[(8, 1, "vim", 5, Some("elsewhere"))]), None);
        // Not told: also what Linux would let pass, as older than the folder,
        // in every session, or started by one that is seen elsewhere.
        assert_eq!(found(&[(7, 1, "node", -3600, None)]), Some((7, true)));
        assert_eq!(found(&[(7, 1, "ssh-agent", 5, None)]), Some((7, true)));
        let child = [
            (7, 1, "bash", 5, Some("elsewhere")),
            (8, 7, "node", 5, None),
        ];
        assert_eq!(found(&child), Some((8, true)));
    }

    /// The real processes of the machine the test runs on.
    #[test]
    fn a_program_that_works_there_is_found() {
        let folder = tempfile::tempdir().expect("a folder");
        let folder = folder.path().canonicalize().expect("its path");
        let mut sleeper = std::process::Command::new("sleep")
            .arg("60")
            .current_dir(&folder)
            .spawn()
            .expect("a sleeper");
        let found = program_on_mac(&folder);
        let _ = sleeper.kill();
        let _ = sleeper.wait();
        let found = found.expect("it can be told").expect("a program");
        assert_eq!((found.pid, found.is_hidden), (sleeper.id(), false));
    }

    #[test]
    fn its_parents_say_where_it_was_started() {
        let machine = machine();
        machine.run((7, 1), "bash", 5, Some("elsewhere"));
        machine.run((8, 7), "sh", 5, None);
        machine.run((9, 8), "node", 5, None);
        assert_eq!(machine.found(), None);
        // `sg docker -c "cd <worktree> && ..."` from elsewhere.
        let command = format!("sh\0-c\0cd {} && x\0", machine.worktree.display());
        let of_the_shell = machine.root.path().join("proc/8/cmdline");
        std::fs::write(of_the_shell, command).expect("written");
        assert!(matches!(machine.found(), Some((8 | 9, true))));
    }
}
