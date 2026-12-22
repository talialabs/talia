//! What a worktree has that nobody could get back, and who works in it.
//!
//! Upstream removes a worktree with all that is in it once the user says yes
//! to "Delete the worktree too?". That question does not say what is lost, and
//! here a second server may work on the same machine, so talia looks first.
//!
//! [`what_would_be_lost`] is the one answer to "can something here be lost?":
//! for the removal after that question, and for the storage cleanup. Whatever
//! else can hold work belongs in there, not in one of the two.

use std::io::ErrorKind;
use std::path::Path;
use std::time::Duration;

use talia_git::{GitDriver, UnsavedWork};
use talia_prims::Clock;

use crate::measure::{Keep, measure};

/// An agent or a terminal that was told to end is given ten seconds.
const LOOKS: u32 = 50;
const PAUSE: Duration = Duration::from_millis(200);

/// A program whose current folder is in a worktree.
pub(crate) struct Program {
    pub name: String,
    pub pid: u32,
}

/// Whoever started it: agents of another server, the user's own terminals.
/// Only Linux tells; elsewhere none is found.
fn program_in(folder: &Path) -> Option<Program> {
    let processes = std::fs::read_dir("/proc").ok()?;
    processes.flatten().find_map(|process| {
        let pid = process.file_name().to_str()?.parse().ok()?;
        // Unreadable for the programs of other users.
        let works_in = std::fs::read_link(process.path().join("cwd")).ok()?;
        works_in.starts_with(folder).then(|| {
            let name = std::fs::read_to_string(process.path().join("comm"));
            let name = name.unwrap_or_default().trim_end().to_owned();
            Program { name, pid }
        })
    })
}

/// Why nothing may go from the folder by itself: a program works in it, or that
/// cannot be known on this system. `folder` is its real path.
pub(crate) async fn occupied(folder: &Path) -> Option<String> {
    let folder = folder.to_owned();
    let looked = tokio::task::spawn_blocking(move || {
        let can_tell = std::fs::read_link("/proc/self/cwd").is_ok();
        can_tell.then(|| program_in(&folder))
    });
    match looked.await {
        Ok(Some(None)) => None,
        Ok(Some(Some(Program { name, pid }))) => {
            Some(format!("`{name}` (process {pid}) runs in it"))
        }
        Ok(None) | Err(_) => Some("cannot tell whether a program runs in it".to_owned()),
    }
}

async fn look(folder: &Path) -> Option<Program> {
    let folder = folder.to_owned();
    let found = tokio::task::spawn_blocking(move || program_in(&folder));
    found.await.ok().flatten()
}

/// What a worktree has that would go with it.
#[derive(Debug)]
pub(crate) enum Loss {
    Work(UnsavedWork),
    Folder(Keep),
    /// That could not be found out.
    Unknown(talia_git::Error),
}

/// How many bytes removing the worktree frees, if nothing is lost with it.
/// Ignored files count as nothing, except repositories. `worktree` is its real
/// path. Programs that run in it are another question: [`occupied`].
pub(crate) async fn what_would_be_lost(git: &GitDriver, worktree: &Path) -> Result<u64, Loss> {
    let unsaved = git.unsaved_work(worktree).await;
    if let Some(work) = unsaved.map_err(Loss::Unknown)? {
        return Err(Loss::Work(work));
    }
    let measured = measure(worktree).await;
    match measured.keep {
        Some(keep) => Err(Loss::Folder(keep)),
        None => Ok(measured.bytes),
    }
}

/// Waits for programs in the worktree to end, which an agent that was just
/// stopped still does. `worktree` is its real path.
pub(crate) async fn program_to_wait_for(clock: &dyn Clock, worktree: &Path) -> Option<String> {
    let mut looks = 1;
    while let Some(Program { name, pid }) = look(worktree).await {
        if looks == LOOKS {
            return Some(format!(
                "`{name}` (process {pid}) still runs in the worktree."
            ));
        }
        looks += 1;
        clock.sleep(PAUSE).await;
    }
    None
}

/// What would be lost with the worktree, as the user is told, or `None`.
/// A folder that is no linked worktree is left to git, which refuses it, and so
/// is one with changes unless somebody asked to `force` git.
pub(crate) async fn reason_to_keep(
    git: &GitDriver,
    worktree: &Path,
    force: bool,
) -> Option<String> {
    match tokio::fs::symlink_metadata(worktree.join(".git")).await {
        Ok(git) if git.is_dir() => return None,
        Err(error) if error.kind() == ErrorKind::NotFound => return None,
        _ => {}
    }
    let lost = match what_would_be_lost(git, worktree).await {
        Ok(_) => return None,
        Err(Loss::Unknown(error)) => {
            return Some(format!(
                "Could not check what would be lost with the worktree. {error}"
            ));
        }
        Err(Loss::Folder(Keep::NotInspected)) => {
            return Some("The worktree could not be fully inspected, so it stays.".to_owned());
        }
        Err(Loss::Folder(Keep::Repository)) => {
            "another repository or worktree inside it".to_owned()
        }
        Err(Loss::Work(UnsavedWork::Changes { .. })) if !force => return None,
        Err(Loss::Work(work)) => match work {
            UnsavedWork::HalfDone => "a merge, rebase or bisect that is not finished".to_owned(),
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
