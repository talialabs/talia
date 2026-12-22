//! What a worktree has that nobody could get back, and who works in it.
//!
//! Upstream removes a worktree with all that is in it once the user says yes
//! to "Delete the worktree too?". That question does not say what is lost, and
//! here a second server may work on the same machine, so talia looks first.

use std::path::{Path, PathBuf};
use std::time::Duration;

use talia_git::GitDriver;
use talia_prims::Clock;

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

/// Why the worktree has to stay, or `None`. `worktree` is its real path.
/// A folder without a repository of its own is left to git, which refuses it,
/// and so is one with changes unless somebody asked to `force` git.
pub(crate) async fn reason_to_keep(
    git: &GitDriver,
    clock: &dyn Clock,
    worktree: PathBuf,
    force: bool,
) -> Option<String> {
    if !tokio::fs::try_exists(&worktree).await.unwrap_or(true) {
        return None;
    }
    let mut looks = 1;
    while let Some(Program { name, pid }) = look(&worktree).await {
        if looks == LOOKS {
            return Some(format!(
                "The worktree was kept: `{name}` (process {pid}) still runs in it."
            ));
        }
        looks += 1;
        clock.sleep(PAUSE).await;
    }
    if !tokio::fs::try_exists(worktree.join(".git"))
        .await
        .unwrap_or(true)
    {
        return None;
    }
    let unsaved = match git.unsaved_work(&worktree).await {
        Ok(unsaved) => unsaved,
        Err(error) => {
            return Some(format!(
                "The worktree was kept: could not check what would be lost with it. {error}"
            ));
        }
    };
    let lost = match (unsaved.uncommitted, unsaved.unreachable) {
        (false, 0) => return None,
        (true, _) if !force => return None,
        (true, 0) => "changes that are not committed".to_owned(),
        (false, count) => commits(count),
        (true, count) => format!("changes that are not committed, and {}", commits(count)),
    };
    Some(format!(
        "The worktree was kept: it has {lost}. If you do not need them, remove it with \
         `git worktree remove --force`."
    ))
}

fn commits(count: u64) -> String {
    match count {
        1 => "1 commit that is on no branch".to_owned(),
        count => format!("{count} commits that are on no branch"),
    }
}
