//! A worktree that git did not finish, as a killed server leaves it: nothing works
//! in it, and nothing of it is deleted. The sentence says how a person goes on.
//!
//! Upstream has no such check (`restoreMissingWorktree.ts` takes each folder with
//! a `.git` for whole).

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use talia_git::{GitDriver, resolve_path};

use crate::VcsError;
use crate::feature::Services;
use crate::records;
use crate::tasks::is_unfinished;
use crate::undo::{as_git_writes, is_record_of, quoted};

const WAIT: &str = "If git is still at work there, wait for it.";

/// How long a creation of this server's is waited for: a filter that hangs must
/// not hold every terminal and git action for good.
const CREATION_WAIT: Duration = Duration::from_secs(30);
/// `git worktree add` has zeros in HEAD for some milliseconds before it names
/// the branch.
const UNNAMED_PAUSE: Duration = Duration::from_millis(100);
/// Said of one that this server is still making: no command, which would take
/// it from under the making.
const STILL_MADE: &str = "This worktree is still being made. Try again when it is done.";
/// The same for a removal, which nobody can ask for again once the thread is
/// deleted.
const STILL_MADE_STAYS: &str = "This worktree is still being made, so it stays.";

/// This server was still making it after [`CREATION_WAIT`].
struct StillMade;

/// An unfinished worktree, as git has it.
#[derive(Clone)]
struct Half {
    /// Its top folder.
    at: PathBuf,
    /// The repository it is of, to run git in.
    repository: PathBuf,
    /// The git folder of that.
    common: PathBuf,
    /// Git's record of it.
    record: PathBuf,
}

impl Half {
    /// Whether HEAD says neither a branch nor a commit: without the branch no
    /// creation can be waited for.
    fn is_unnamed(&self) -> bool {
        let head = fs::read_to_string(self.record.join("HEAD")).unwrap_or_default();
        let head = head.trim_end();
        !head.is_empty() && head.bytes().all(|byte| byte == b'0')
    }

    fn branch(&self) -> Option<String> {
        let head = fs::read_to_string(self.record.join("HEAD")).ok()?;
        Some(head.strip_prefix("ref: refs/heads/")?.trim_end().to_owned())
    }

    /// `git … worktree <verb>` for it, as a person can run it.
    fn command(&self, verb: &str) -> String {
        // Where `safe.bareRepository` is `explicit`, git does not find a bare
        // repository, or a submodule's git folder, unless it is named.
        let of = match self.common.ends_with(".git") {
            true => format!("-C {}", quoted(&self.repository)),
            false => format!("--git-dir={}", quoted(&self.common)),
        };
        format!("`git {of} worktree {verb} {}`", quoted(&self.at))
    }

    /// Why nothing may work in it, with `again` for what happens afterwards.
    fn refusal(&self, again: &str) -> String {
        format!(
            "git did not finish checking out this worktree. Move what is yours out of it, then \
             {} removes it{again}. {WAIT}",
            self.command("remove -f -f")
        )
    }
}

/// Why nothing may be taken from `folder`, for a caller outside this crate's
/// services: git did not finish the worktree that it is in.
pub async fn unfinished_worktree(folder: &Path) -> Option<String> {
    let folder = folder.to_owned();
    let half = looked(move || half_around(&folder)).await?;
    Some(half.refusal(""))
}

/// [`is_unfinished`], but a plain worktree can be a person's own, and to refuse
/// theirs would offer to delete their files. So it takes a `locked`, saying what
/// git or this server says while making one; git translates its word, and then
/// only the `index.lock` beside it tells. An `index.lock` alone is what a killed
/// first `git add` leaves in a person's `--no-checkout` worktree.
fn is_half(record: &Path) -> bool {
    is_unfinished(record)
        && fs::symlink_metadata(record.join("locked")).is_ok()
        && (fs::symlink_metadata(record.join("index.lock")).is_ok() || is_locked_in_making(record))
}

/// Whether its lock says what git or this server says while making a worktree.
/// A whole one has it too when the making was cut off before the unlock.
fn is_locked_in_making(record: &Path) -> bool {
    let making =
        |reason: String| reason.trim_end() == "initializing" || reason.starts_with("t3-create-");
    fs::read_to_string(record.join("locked")).is_ok_and(making)
}

/// The command that removes the worktree whose top folder is `folder`, if its
/// lock says `reason`: for one of this server's that has an index, which
/// [`is_half`] leaves alone.
pub async fn locked_worktree(folder: &Path, reason: &str) -> Option<String> {
    let (folder, reason) = (folder.to_owned(), reason.to_owned());
    looked(move || {
        let found = worktree_around(&folder).filter(|it| it.at == folder)?;
        let lock = fs::read_to_string(found.record.join("locked")).ok()?;
        (lock.trim_end() == reason).then(|| found.command("remove -f -f"))
    })
    .await
}

/// The unfinished worktree that `folder` is in.
fn half_around(folder: &Path) -> Option<Half> {
    worktree_around(folder).filter(|it| is_half(&it.record))
}

/// The linked worktree that `folder` is in, in any state.
fn worktree_around(folder: &Path) -> Option<Half> {
    let at = folder
        .ancestors()
        .find(|it| fs::symlink_metadata(it.join(".git")).is_ok())?;
    let record = record_of(at)?;
    let common = fs::read_to_string(record.join("commondir")).ok()?;
    let common = resolve_path(&record, common.trim_end());
    let repository = match common.parent() {
        Some(parent) if common.ends_with(".git") => parent.to_owned(),
        _ => common.clone(),
    };
    Some(Half {
        at: at.to_owned(),
        repository,
        common,
        record,
    })
}

/// Git's record of the worktree whose top folder is `at`, as its `.git` names
/// it. git-annex leaves a link to the record where git wrote a file, which
/// counts if the record names `at` in turn, as for the removal in `talia-git`.
fn record_of(at: &Path) -> Option<PathBuf> {
    let git = at.join(".git");
    match fs::read_link(&git) {
        Ok(link) if git.is_dir() => {
            let record = resolve_path(at, &link.to_string_lossy());
            let back = fs::read_to_string(record.join("gitdir")).ok()?;
            let back = resolve_path(&record, back.trim_end_matches(['\r', '\n']));
            let back = fs::canonicalize(back.parent()?).ok()?;
            (back == fs::canonicalize(at).ok()?).then_some(record)
        }
        _ => {
            let file = fs::read_to_string(&git).ok()?;
            let target = file.strip_prefix("gitdir: ")?;
            Some(resolve_path(at, target.trim_end_matches(['\r', '\n'])))
        }
    }
}

/// The unfinished worktree that the git folder `common` has at `worktree`, where
/// no checkout is.
fn half_gone(common: &Path, repository: &Path, worktree: &Path) -> Option<Half> {
    if fs::symlink_metadata(worktree.join(".git")).is_ok() {
        return None;
    }
    let was_at = as_git_writes(worktree);
    let records = fs::read_dir(common.join("worktrees")).ok()?;
    let mut records = records.filter_map(Result::ok).map(|it| it.path());
    let record = records.find(|it| is_record_of(it, &was_at) && is_half(it))?;
    Some(Half {
        at: worktree.to_owned(),
        repository: repository.to_owned(),
        common: common.to_owned(),
        record,
    })
}

async fn looked<T: Send + 'static>(look: impl FnOnce() -> Option<T> + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(look).await.ok().flatten()
}

impl Services {
    /// Why nothing may work in `folder`: git did not finish the worktree that it
    /// is in. Waits first while this server is still making that.
    pub(crate) async fn unfinished_in(&self, folder: &Path) -> Option<String> {
        let at = folder.to_owned();
        let half = match settled(&self.workflow.git, move || half_around(&at)).await {
            None => return self.unfinished_left(folder).await,
            Some(Err(StillMade)) => return Some(STILL_MADE.to_owned()),
            Some(Ok(half)) => half,
        };
        let makes_it = self.is_managed_worktree(&half.at.to_string_lossy()).await;
        let again = match makes_it {
            true => ", and the next message makes it again",
            false => "",
        };
        Some(half.refusal(again))
    }

    /// The same for a worktree of this server's that has lost its `.git`, so
    /// that nothing in it names git's record: each project's repository is asked.
    async fn unfinished_left(&self, folder: &Path) -> Option<String> {
        let folder = folder.to_owned();
        let below = looked(move || {
            let without_git = |it: &&Path| fs::symlink_metadata(it.join(".git")).is_err();
            let below = folder.ancestors().take_while(without_git);
            Some(below.map(Path::to_owned).collect::<Vec<_>>())
        });
        for at in below.await? {
            if !self.is_managed_worktree(&at.to_string_lossy()).await {
                continue;
            }
            let projects = records::projects(&self.store).await;
            let projects =
                projects.inspect_err(|error| tracing::warn!(%error, "could not read the projects"));
            for project in projects.ok()?.values() {
                let repository = Path::new(&project.workspace_root);
                if let Some(why) = self.unfinished_gone(repository, &at).await {
                    return Some(why);
                }
            }
            return None;
        }
        None
    }

    /// Refuses a `git` command of the app that would change such a worktree.
    pub(crate) async fn refuse_unfinished(
        &self,
        operation: &str,
        command: &str,
        cwd: &str,
    ) -> Result<(), VcsError> {
        match self.unfinished_in(Path::new(cwd)).await {
            Some(why) => Err(VcsError::command(operation, command, cwd, &why)),
            None => Ok(()),
        }
    }

    /// The same for a folder that is gone, or has no checkout left, while
    /// `repository` still has the unfinished worktree there: git adds no other
    /// one then.
    pub(crate) async fn unfinished_gone(
        &self,
        repository: &Path,
        worktree: &Path,
    ) -> Option<String> {
        let common = self.git_folder_of(repository).await.ok()?;
        let (repository, worktree) = (repository.to_owned(), worktree.to_owned());
        let half = settled(&self.workflow.git, move || {
            half_gone(&common, &repository, &worktree)
        });
        let Ok(half) = half.await? else {
            return Some(STILL_MADE.to_owned());
        };
        // git removes no worktree from a folder that has no checkout in it.
        let in_the_way = match tokio::fs::symlink_metadata(&half.at).await {
            Ok(_) => "Move that folder away, then ",
            Err(_) => "",
        };
        Some(format!(
            "git still holds the unfinished worktree of this thread, which it did not finish \
             checking out. {in_the_way}{} lets it go, and the next message makes it again. {WAIT}",
            half.command("remove -f -f")
        ))
    }
}

/// What `look` finds once no creation of this server is at work on it.
async fn settled(
    git: &GitDriver,
    look: impl Fn() -> Option<Half> + Clone + Send + 'static,
) -> Option<Result<Half, StillMade>> {
    let mut half = looked(look.clone()).await?;
    // One that was killed just then stays so, and is refused as it stands.
    if half.is_unnamed() {
        tokio::time::sleep(UNNAMED_PAUSE).await;
        half = looked(look.clone()).await?;
    }
    let Some(branch) = half.branch() else {
        return Some(Ok(half));
    };
    let over = git.creation_over(&half.repository, &branch);
    let waited = tokio::time::timeout(CREATION_WAIT, over).await;
    // Over or not, what is there now is what counts.
    let half = looked(look).await?;
    Some(waited.map(|()| half).map_err(|_| StillMade))
}

/// The worktree whose top folder is `folder`, not one that it lies in, if it is
/// half or its lock is one of a making: waited for, as [`settled`] does.
async fn in_making(git: &GitDriver, folder: &Path) -> Option<Result<Half, StillMade>> {
    let at = folder.to_owned();
    settled(git, move || {
        let found = worktree_around(&at).filter(|it| it.at == at);
        found.filter(|it| is_half(&it.record) || is_locked_in_making(&it.record))
    })
    .await
}

/// [`STILL_MADE`] for a worktree that this server is still making, after
/// waiting for that. A removal asks before it looks for programs: the git that
/// fills the folder, or a hook of it, runs in it.
pub(crate) async fn still_made(git: &GitDriver, folder: &Path) -> Option<String> {
    let found = in_making(git, folder).await;
    matches!(found, Some(Err(StillMade))).then(|| STILL_MADE_STAYS.to_owned())
}

/// Why a worktree is not removed while it is locked or git has not finished it,
/// or `None`. `remove -f -f` is named only for one that [`is_half`] counts:
/// under anyone else's lock is what they mean to keep. A whole one with a lock
/// of a making gets the unlock, which deletes nothing, as upstream advises.
pub(crate) async fn held(git: &GitDriver, folder: &Path) -> Option<String> {
    let found = match in_making(git, folder).await {
        Some(Err(StillMade)) => return Some(STILL_MADE_STAYS.to_owned()),
        Some(Ok(half)) if is_half(&half.record) => return Some(half.refusal("")),
        found => found.and_then(Result::ok),
    };
    let at = folder.to_owned();
    looked(move || {
        const LOCKED: &str = "The worktree is locked, so it stays.";
        let top = worktree_around(&at).filter(|it| it.at == at)?;
        // Said here whatever it holds: talia-git would name `-f -f` for it.
        let lock = match fs::read(top.record.join("locked")) {
            Ok(lock) => String::from_utf8_lossy(&lock).into_owned(),
            Err(error) if error.kind() == ErrorKind::NotFound => return None,
            Err(_) => return Some(LOCKED.to_owned()),
        };
        let said = match lock.trim() {
            "" => LOCKED.to_owned(),
            reason => format!("{LOCKED} Lock reason: {reason}"),
        };
        // A lock that somebody set since the first look is theirs to lift.
        Some(match found.filter(|_| is_locked_in_making(&top.record)) {
            // Without `--force`, so git keeps one with changed or new files.
            Some(cut_off) => format!(
                "{said}. If its making was cut off, make sure that git and its hooks have \
                 stopped and save your work, then run {} and {}.",
                cut_off.command("unlock"),
                cut_off.command("remove")
            ),
            None => said,
        })
    })
    .await
}

/// What git writes into the lock of `git worktree add --lock` without `--reason`.
const LOCKED_BY_ADD: &[u8] = b"added with --lock";

/// Whether the worktree whose top folder is `folder` has a lock that keeps the
/// project's own command away: any but the one of a bare `add --lock`, which the
/// project's commands take on and off. Also where that cannot be told.
pub(crate) async fn is_locked(folder: &Path) -> bool {
    let at = folder.to_owned();
    let found = looked(move || {
        let found = worktree_around(&at).filter(|it| it.at == at)?;
        Some(match fs::read(found.record.join("locked")) {
            Ok(reason) => reason.trim_ascii_end() != LOCKED_BY_ADD,
            Err(error) => error.kind() != ErrorKind::NotFound,
        })
    });
    found.await.unwrap_or(true)
}
