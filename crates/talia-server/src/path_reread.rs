//! The login shell's `PATH` read again while the server runs
//! (`refreshPathFromLoginShell`, `os-jank.ts`), so "Refresh providers" and
//! "Rescan" find what was installed since the start.
//!
//! A running program cannot change its own environment without `unsafe`. So
//! the `PATH` taken up at the start has names in it that lead nowhere yet:
//! `<state>/talia-login-path/<pid>/0` to `31`. A folder the shell names later
//! becomes a link at one of them, and every lookup and every program started,
//! whenever it got its copy of `PATH`, finds what is there. The first sixteen
//! are ahead of every folder, for what the profile puts first; the others
//! follow what the shell named at the start, for what it puts last.

use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use talia_app::{Feature, LoginPath, Registry, Rescan};
use talia_mcp::{account_shell, read_variables_within};
use talia_prims::{Clock, SystemClock};

use crate::login_path::{LIMIT, candidates};

const MARK: &str = "talia-login-path";
/// The names ahead of every folder, and as many after the shell's.
const BLOCK: usize = 16;
/// `Effect.cachedWithTTL(Duration.seconds(10))`.
const KEPT_MILLIS: i64 = 10_000;

/// The folder of names and which of them `folder` is, if it is one.
fn slot_of(folder: &str) -> Option<(&Path, usize)> {
    let path = Path::new(folder);
    let index = path.file_name()?.to_str()?.parse().ok()?;
    let own = path.parent()?;
    own.file_name()?.to_str()?.parse::<u32>().ok()?;
    (own.parent()?.file_name()? == MARK).then_some((own, index))
}

/// `path` with every such name, as a talia that started this one has them, as
/// the folder it leads to.
pub(crate) fn without_links(path: &str) -> String {
    let folder = |folder: &str| match slot_of(folder) {
        Some(_) => std::fs::read_link(folder)
            .ok()?
            .into_os_string()
            .into_string()
            .ok(),
        None => Some(folder.to_owned()),
    };
    path.split(':')
        .filter_map(folder)
        .collect::<Vec<_>>()
        .join(":")
}

/// This process's folder of names, unless the state directory cannot be part of
/// a `PATH`.
pub(crate) fn folder_for(state_dir: &Path) -> Option<PathBuf> {
    let usable = state_dir.is_absolute() && !state_dir.to_str()?.contains(':');
    usable.then(|| state_dir.join(MARK).join(std::process::id().to_string()))
}

/// Takes away the links of servers that are gone, and of an earlier one with
/// this process id.
pub(crate) fn clear(state_dir: &Path) {
    let Ok(folders) = std::fs::read_dir(state_dir.join(MARK)) else {
        return;
    };
    for folder in folders.flatten() {
        let name = folder.file_name();
        let Some(id) = name.to_str().and_then(|name| name.parse::<u32>().ok()) else {
            continue;
        };
        let alive = i32::try_from(id)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
            .is_some_and(|id| {
                rustix::process::test_kill_process(id) != Err(rustix::io::Errno::SRCH)
            });
        if id == std::process::id() || !alive {
            // Only links are in it, and they are not followed.
            let _ = std::fs::remove_dir_all(folder.path());
        }
    }
}

/// `path` with the names of `folder`: half ahead of it, half after its leading
/// folders that are in `found`, which the shell named.
pub(crate) fn start_path(path: &str, found: Option<&str>, folder: &Path) -> Option<String> {
    // Without a `PATH` the system has one of its own, which names would hide.
    if path.is_empty() {
        return None;
    }
    let entries: Vec<&str> = path.split(':').collect();
    let named = |entry: &&str| found.is_some_and(|found| found.split(':').any(|it| it == *entry));
    let after = entries.iter().take_while(|entry| named(entry)).count();
    let names = |from: usize| {
        (from..from + BLOCK).map(|index| Some(folder.join(index.to_string()).to_str()?.to_owned()))
    };
    let mut all: Vec<String> = names(0).collect::<Option<_>>()?;
    all.extend(entries[..after].iter().map(|&entry| entry.to_owned()));
    for name in names(BLOCK) {
        all.push(name?);
    }
    all.extend(entries[after..].iter().map(|&entry| entry.to_owned()));
    Some(all.join(":"))
}

/// What the names lead to once the shell has named `shell`: those ahead of all
/// folders, then those after the shell's. `base` is in `PATH` itself, `slotted`
/// was linked before, and `stale` is the folder of fnm's earlier shell.
fn placed(
    shell: &str,
    base: &[String],
    slotted: &[String],
    stale: Option<&str>,
) -> (Vec<String>, Vec<String>) {
    let old = |folder: &str| {
        stale.is_some_and(|stale| {
            folder
                .strip_prefix(stale)
                .is_some_and(|below| below.is_empty() || below.starts_with('/'))
        })
    };
    let mut named: Vec<&str> = Vec::new();
    for folder in shell.split(':') {
        // A link to a folder of its own name would lead somewhere else.
        let usable = folder.starts_with('/') && slot_of(folder).is_none() && !old(folder);
        if usable && !named.contains(&folder) {
            named.push(folder);
        }
    }
    let known = |folder: &&str| base.iter().any(|it| it == folder);
    let first = named.iter().position(known).unwrap_or(named.len());
    let new = |folders: &[&str]| -> Vec<String> {
        let new = folders.iter().filter(|folder| !known(folder));
        new.map(|&folder| folder.to_owned()).collect()
    };
    let mut ahead = new(&named[..first]);
    let mut after = new(&named[first..]);
    // What was found once stays, as upstream's merge keeps it.
    let kept = slotted
        .iter()
        .filter(|folder| !named.contains(&folder.as_str()) && !old(folder));
    after.extend(kept.cloned());
    if ahead.len() > BLOCK {
        after.splice(0..0, ahead.split_off(BLOCK));
    }
    if after.len() > BLOCK {
        tracing::warn!(
            left_out = after.len() - BLOCK,
            "the login shell names more new folders than are taken; start talia again for all"
        );
        after.truncate(BLOCK);
    }
    (ahead, after)
}

fn link(folder: &Path, ahead: &[String], after: &[String]) -> io::Result<()> {
    std::fs::create_dir_all(folder)?;
    let next = folder.join("next");
    // From the last name: a folder that moves up is in both for a moment,
    // never in neither.
    for index in (0..2 * BLOCK).rev() {
        let want = match index.checked_sub(BLOCK) {
            Some(index) => after.get(index),
            None => ahead.get(index),
        };
        let at = folder.join(index.to_string());
        let gone = |done: io::Result<()>| match done {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
        match want {
            Some(want) if std::fs::read_link(&at).is_ok_and(|is| is == Path::new(want)) => {}
            Some(want) => {
                gone(std::fs::remove_file(&next))?;
                symlink(want, &next)?;
                std::fs::rename(&next, &at)?;
            }
            None => gone(std::fs::remove_file(&at))?,
        }
    }
    Ok(())
}

struct Links {
    folder: PathBuf,
    /// What `PATH` names besides them.
    base: Vec<String>,
}

#[derive(Default)]
struct State {
    /// When each kind of rescan last had an answer, or none in time.
    done: [Option<i64>; 2],
    slotted: Vec<String>,
    /// `FNM_MULTISHELL_PATH` of the last shell that named one.
    multishell: Option<String>,
}

pub struct Reread {
    /// Without them, as in a test's own process, nothing is read.
    links: Option<Links>,
    /// Only the user's own shell counts: a fallback's `PATH` is not theirs.
    shell: Option<String>,
    clock: Arc<dyn Clock>,
    reads: AtomicU64,
    state: tokio::sync::Mutex<State>,
}

impl Reread {
    /// For the `PATH` this process was started with.
    pub fn here(clock: Arc<dyn Clock>) -> Self {
        let set = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
        let shell = candidates(set("SHELL"), account_shell()).into_iter().next();
        Self::new(
            &set("PATH").unwrap_or_default(),
            shell,
            set("FNM_MULTISHELL_PATH"),
            clock,
        )
    }

    fn new(
        path: &str,
        shell: Option<String>,
        multishell: Option<String>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        let own = std::process::id().to_string();
        let folder = path
            .split(':')
            .filter_map(slot_of)
            .find(|(folder, _)| folder.file_name().is_some_and(|name| name == own.as_str()));
        let links = folder.map(|(folder, _)| Links {
            folder: folder.to_owned(),
            base: path
                .split(':')
                .filter(|folder| slot_of(folder).is_none())
                .map(str::to_owned)
                .collect(),
        });
        Self {
            links,
            shell,
            clock,
            reads: AtomicU64::new(0),
            state: tokio::sync::Mutex::new(State {
                multishell,
                ..State::default()
            }),
        }
    }

    /// `refreshPathFromLoginShell`. A shell that fails, takes too long or names
    /// no `PATH` leaves everything as it was.
    async fn read(&self, links: &Links, state: &mut State) {
        let Some(shell) = &self.shell else {
            return;
        };
        let names = ["PATH", "FNM_MULTISHELL_PATH"].map(str::to_owned);
        let shell = Path::new(shell);
        // Says itself why there is no answer.
        let Some(read) = read_variables_within(shell, &names, &*self.clock, LIMIT).await else {
            return;
        };
        let Some(path) = read.get("PATH") else {
            tracing::warn!(shell = %shell.display(), "no PATH from the login shell; it is unchanged");
            return;
        };
        let multishell = read.get("FNM_MULTISHELL_PATH");
        let stale = match (multishell, &state.multishell) {
            (Some(new), Some(old)) if new != old => Some(old.as_str()),
            _ => None,
        };
        // The shell inherited the names; what they lead to is where they stand.
        let path = without_links(path);
        let (ahead, after) = placed(&path, &links.base, &state.slotted, stale);
        if let Err(error) = link(&links.folder, &ahead, &after) {
            tracing::warn!(%error, "the login shell's new folders could not be added to PATH");
            return;
        }
        state.slotted = [ahead, after].concat();
        if let Some(multishell) = multishell {
            state.multishell = Some(multishell.clone());
        }
    }
}

#[async_trait]
impl LoginPath for Reread {
    async fn reread(&self, by: Rescan) {
        let Some(links) = &self.links else {
            return;
        };
        let seen = self.reads.load(Ordering::SeqCst);
        let mut state = self.state.lock().await;
        let now = self.clock.now_millis();
        // One that ran while this one waited is this one's too.
        let shared = self.reads.load(Ordering::SeqCst) != seen;
        let kept = state.done[by as usize].is_some_and(|at| now - at < KEPT_MILLIS);
        if !shared && !kept {
            self.read(links, &mut state).await;
            self.reads.fetch_add(1, Ordering::SeqCst);
        }
        if shared || !kept {
            state.done[by as usize] = Some(self.clock.now_millis());
        }
    }
}

/// Hands [`Reread`] to the two methods that rescan.
pub struct LoginPathFeature;

impl Feature for LoginPathFeature {
    fn name(&self) -> &'static str {
        "login-path"
    }

    fn register(&self, app: &mut Registry) {
        let reread = Reread::here(Arc::new(SystemClock::new()));
        app.provides::<dyn LoginPath>(Arc::new(reread));
    }
}

#[cfg(test)]
mod tests;
