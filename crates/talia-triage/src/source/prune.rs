//! Old clones of the source are deleted, as upstream deletes them
//! (`pruneSourceCache` of `TriageService.ts`), but talia looks harder first:
//! only what a server made itself goes, and never what somebody may still
//! want. When one cannot tell, the clone stays.

use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use talia_git::OutputMode;

use super::{Inner, is_hex, staging_of};

/// In a clone's `.git` once a server has made it: its commit, and when a
/// session was last sent to it.
const MARKER: &str = "talia-triage";

/// How long a clone stays after the last session that was sent to it. That
/// session's thread reads it by its path, which nothing here can see.
const KEPT_FOR: Duration = Duration::from_secs(14 * 24 * 60 * 60);

/// Output past this is not read in part: the clone stays.
const MOST_SAID: usize = 1024 * 1024;
const LIMIT: Duration = Duration::from_secs(60);

pub(super) async fn mark(clone: &Path, commit: &str, now: i64) -> std::io::Result<()> {
    tokio::fs::write(clone.join(".git").join(MARKER), format!("{commit} {now}\n")).await
}

/// A folder itself, not a link to one.
async fn is_folder(path: &Path) -> bool {
    tokio::fs::symlink_metadata(path)
        .await
        .is_ok_and(|found| found.is_dir())
}

/// Surely not there: an error of another kind is no answer.
async fn is_missing(path: &Path) -> bool {
    let found = tokio::fs::symlink_metadata(path).await;
    matches!(found, Err(error) if error.kind() == ErrorKind::NotFound)
}

/// The commit and time in the marker of a clone a server made. `None` for
/// anything else: a link anywhere on the way, or a marker that says no such
/// thing.
async fn marked(clone: &Path) -> Option<(String, i64)> {
    if !is_folder(clone).await || !is_folder(&clone.join(".git")).await {
        return None;
    }
    let marker = clone.join(".git").join(MARKER);
    let found = tokio::fs::symlink_metadata(&marker).await.ok()?;
    if !found.is_file() || found.len() > 128 {
        return None;
    }
    let text = tokio::fs::read_to_string(marker).await.ok()?;
    let (commit, handed_out) = text.strip_suffix('\n')?.split_once(' ')?;
    Some((commit.to_owned(), handed_out.parse().ok()?))
}

/// What `git count-objects -v` says of a repository with no object outside its
/// packs, and nothing it does not know.
fn has_no_loose_object(counted: &str) -> bool {
    let quiet = |line: &str| match line.split_once(": ") {
        Some(("count" | "size" | "prune-packable" | "garbage" | "size-garbage", number)) => {
            number == "0"
        }
        Some(("in-pack" | "packs" | "size-pack", _)) => true,
        _ => false,
    };
    counted.lines().any(|line| line == "count: 0") && counted.lines().all(quiet)
}

/// Whether every pack is one that origin sent to a partial clone, which git
/// marks with a `.promisor` file. Anything else in the folder is a no.
async fn has_only_packs_of_origin(objects: &Path) -> std::io::Result<bool> {
    let packs = objects.join("pack");
    if !is_folder(objects).await || !is_folder(&packs).await {
        return Ok(false);
    }
    let mut entries = tokio::fs::read_dir(packs).await?;
    let mut names = HashSet::new();
    while let Some(entry) = entries.next_entry().await? {
        let Ok(name) = entry.file_name().into_string() else {
            return Ok(false);
        };
        if !entry.file_type().await?.is_file() {
            return Ok(false);
        }
        names.insert(name);
    }
    Ok(names.iter().all(|name| {
        name.rsplit_once('.').is_some_and(|(stem, kind)| {
            stem.strip_prefix("pack-").is_some_and(is_hex)
                && matches!(kind, "pack" | "idx" | "rev" | "promisor")
                && names.contains(&format!("{stem}.promisor"))
        })
    }))
}

/// The names clones have.
fn is_commit(name: &str) -> bool {
    (4..=40).contains(&name.len())
        && is_hex(name)
        && !name.bytes().any(|it| it.is_ascii_uppercase())
}

impl Inner {
    /// A session is sent to a clone that is already there.
    pub(super) async fn hand_out(&self, clone: &Path, commit: &str) {
        if marked(clone).await.is_some_and(|(of, _)| of == commit)
            && let Err(error) = mark(clone, commit, self.clock.now_millis()).await
        {
            tracing::warn!(%commit, %error, "could not note that the source was used");
        }
    }

    /// Deletes the clones in the cache that nobody wants.
    pub(super) async fn prune(&self, source_dir: &Path) {
        let Ok(_alone) = self.pruning.try_lock() else {
            return;
        };
        // Neither may lead elsewhere: what is moved and deleted is below them.
        let staging = staging_of(source_dir);
        let is_own = is_folder(&staging).await || is_missing(&staging).await;
        if !is_folder(source_dir).await || !is_own {
            return;
        }
        let Ok(mut entries) = tokio::fs::read_dir(source_dir).await else {
            return;
        };
        while let Ok(Some(entry)) = entries.next_entry().await {
            if self.git.stop.is_cancelled() {
                return;
            }
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if !is_commit(&name) {
                continue;
            }
            match self.take(source_dir, &name).await {
                // `remove_dir_all` deletes links, not what they lead to.
                Ok(taken) => match tokio::fs::remove_dir_all(&taken).await {
                    Ok(()) => tracing::info!(clone = %name, "removed an old source clone"),
                    Err(error) => {
                        tracing::warn!(clone = %name, %error, "could not remove an old source clone");
                    }
                },
                Err(reason) => {
                    tracing::debug!(clone = %name, %reason, "an old source clone stays");
                }
            }
        }
    }

    /// Moves the clone out of the cache if nobody wants it, and says where to.
    async fn take(&self, source_dir: &Path, name: &str) -> Result<PathBuf, String> {
        let clone = source_dir.join(name);
        // No session waits for this first look.
        let seen = self.may_go(&clone, name).await?;
        let staging = staging_of(source_dir);
        let failed = |error: std::io::Error| error.to_string();
        tokio::fs::create_dir_all(&staging).await.map_err(failed)?;

        // From here no session of this server is sent to a clone.
        let newest = self.selecting.lock().await;
        if *newest == name {
            return Err("a session was just sent to it".to_owned());
        }
        // Again, for what arrived meanwhile.
        self.may_go(&clone, name).await?;
        // Last: another server that sends a session to it writes a time here.
        if marked(&clone).await != Some(seen) {
            return Err("a session was sent to it meanwhile".to_owned());
        }
        let taken = staging.join(format!("prune-{}", self.uuids.v4()));
        tokio::fs::rename(&clone, &taken).await.map_err(failed)?;
        Ok(taken)
    }

    /// Why the clone has to stay, as the error; else what its marker says.
    async fn may_go(&self, clone: &Path, commit: &str) -> Result<(String, i64), String> {
        let failed = |error: std::io::Error| error.to_string();
        let (of, handed_out) = marked(clone)
            .await
            .ok_or("not a clone that a server made")?;
        if of != commit {
            return Err(format!("it was made as {of}"));
        }
        let kept_for = i64::try_from(KEPT_FOR.as_millis()).unwrap_or(i64::MAX);
        if self.clock.now_millis().saturating_sub(handed_out) < kept_for {
            return Err("a session was sent to it lately".to_owned());
        }
        let git_dir = clone.join(".git");
        if !is_missing(&git_dir.join("commondir")).await {
            return Err("its .git belongs to another repository".to_owned());
        }
        let worktrees = git_dir.join("worktrees");
        if !is_missing(&worktrees).await {
            let mut linked = tokio::fs::read_dir(worktrees).await.map_err(failed)?;
            if linked.next_entry().await.map_err(failed)?.is_some() {
                return Err("it has linked worktrees".to_owned());
            }
        }

        let terminals = self
            .others
            .terminals
            .get()
            .ok_or("nothing says which terminals are open")?;
        let real = tokio::fs::canonicalize(clone).await.map_err(failed)?;
        if terminals.is_open_in(&[clone.to_owned(), real]).await {
            return Err("a terminal is open in it".to_owned());
        }
        let users = self.others.users.get().ok_or("nothing says who uses it")?;
        if let Some(reason) = users.reason_to_keep(clone).await {
            return Err(reason);
        }
        self.nothing_of_its_own(clone, commit).await?;
        Ok((of, handed_out))
    }

    /// Nothing in the clone is only there.
    async fn nothing_of_its_own(&self, clone: &Path, commit: &str) -> Result<(), String> {
        let git = async |args: &[&str]| {
            // Bound, so that neither `core.worktree` nor a repository around
            // the folder answers for it.
            let bound = [
                "--git-dir=.git",
                "--work-tree=.",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.hooksPath=/dev/null",
            ];
            let args: Vec<&str> = bound.iter().chain(args).copied().collect();
            let limits = (OutputMode::Error, MOST_SAID);
            self.asking.run_within(clone, &args, LIMIT, limits).await
        };
        if git(&["remote"]).await?.trim() != "origin" {
            return Err("its remotes were changed".to_owned());
        }
        let from = git(&["config", "--get-all", "remote.origin.url"]).await?;
        if from.strip_suffix('\n') != Some(self.repository.as_str()) {
            return Err("it is a clone of another repository".to_owned());
        }
        let failed = |error: talia_git::Error| error.to_string();
        if let Some(work) = self.driver.unsaved_work(clone).await.map_err(failed)? {
            return Err(format!("it has work of its own ({work:?})"));
        }
        if let Some(file) = self.driver.ignored_file(clone).await.map_err(failed)? {
            return Err(format!("it has ignored files ({file})"));
        }
        // Commits of other branches, local tags, stashes, and those only a
        // reflog names. The one that is checked out as it was made may be on
        // no branch of origin. It is named in full: a short name could be a
        // branch's, and would leave that branch's commits out.
        let head = git(&["rev-parse", "--verify", "HEAD"]).await?;
        let head = head.trim();
        let mut args = vec!["rev-list", "--count", "--all", "--reflog"];
        args.extend(["--not", "--remotes=origin"]);
        args.extend(head.starts_with(commit).then_some(head));
        args.push("--");
        let own = git(&args).await?;
        if own.trim() != "0" {
            return Err("it has commits of its own".to_owned());
        }
        // That count does not see a tag, a tree or a file, nor what nothing
        // names, nor what a branch that origin has since dropped holds. So:
        // no object may be here that origin did not send.
        let counted = git(&["count-objects", "-v"]).await?;
        let objects = clone.join(".git").join("objects");
        let packed = has_only_packs_of_origin(&objects).await;
        if !has_no_loose_object(&counted) || !packed.map_err(|error| error.to_string())? {
            return Err("it has objects that origin did not send".to_owned());
        }
        Ok(())
    }
}
