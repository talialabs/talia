//! `branch.<name>.talia-private = owner/name.private`: a branch with this note
//! holds commits of a private repository, also where no remote of it is left.
//! The note goes along to what talia makes from such a branch. Upstream has
//! none.

use std::path::Path;

use tokio_util::sync::CancellationToken;

use crate::core::Exec;
use crate::driver::GitDriver;
use crate::error::{Error, Result};
use crate::text::ascii_trim;

use super::private::{Look, MAX_OUTPUT, Ways, private_repository, remotes};

const OPERATION: &str = "GitVcsDriver.privateNote";
/// GitHub's longest owner and name are 139 bytes together.
const MAX_NAME_BYTES: usize = 200;

fn key(branch: &str) -> String {
    format!("branch.{branch}.talia-private")
}

/// Whether `name` is what a note says, `owner/name.private`, in characters
/// that are harmless in a setting and in a ref.
#[must_use]
pub fn is_private_name(name: &str) -> bool {
    let plain = |part: &str| {
        let odd = |c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_' | '.');
        !part.starts_with(['.', '-']) && !part.contains("..") && !part.contains(odd)
    };
    name.len() <= MAX_NAME_BYTES
        && name.split_once('/').is_some_and(|(owner, repository)| {
            let named = repository.strip_suffix(".private");
            !owner.is_empty()
                && !owner.ends_with(".lock")
                && plain(owner)
                && plain(repository)
                && named.is_some_and(|named| !named.is_empty())
        })
}

impl GitDriver {
    /// The note of the local branch that `start` is, if it is one and has one.
    /// Where git cannot tell, there is none: in a repository without notes no
    /// branch may fail for this.
    pub(crate) async fn note_of_start(&self, cwd: &Path, start: &str) -> Result<Option<String>> {
        let read = async {
            let wanted = r"^branch\..*\.talia-private$";
            let args = ["config", "-z", "--get-regexp", wanted];
            let exec = Exec::new(OPERATION, cwd, args)
                .allow_failure()
                .max_output(MAX_OUTPUT);
            let listing = self.stdout(exec).await?;
            if listing.is_empty() {
                return Ok(None);
            }
            let args = [
                "rev-parse",
                "--symbolic-full-name",
                "--verify",
                "--quiet",
                "--end-of-options",
                start,
            ];
            let exec = Exec::new(OPERATION, cwd, args).allow_failure();
            let full = self.stdout(exec).await?;
            let branch = ascii_trim(&full).strip_prefix("refs/heads/");
            let wanted = branch.map(key);
            let mut records = listing.split('\0').filter_map(|it| it.split_once('\n'));
            let note = records.find(|(key, _)| wanted.as_deref() == Some(*key));
            Ok::<_, Error>(note.map(|(_, note)| note.to_owned()))
        };
        match read.await {
            Err(Error::Cancelled) => Err(Error::Cancelled),
            Err(error) => {
                tracing::warn!(%error, "could not read whether a branch is private");
                Ok(None)
            }
            found => found,
        }
    }

    /// Notes that `branch` holds commits of `repository`.
    ///
    /// # Errors
    ///
    /// When git cannot write the setting.
    pub async fn write_private_note(
        &self,
        cwd: &Path,
        branch: &str,
        repository: &str,
    ) -> Result<()> {
        self.write_config(cwd, &key(branch), repository).await
    }

    /// Notes a branch that was just made. One that cannot have its note goes
    /// again: git could publish it.
    ///
    /// # Errors
    ///
    /// When git cannot write the setting.
    pub async fn keep_note(&self, cwd: &Path, branch: &str, note: &str) -> Result<()> {
        // A cancel must not leave the branch without its note.
        let kept = self.with_cancel(CancellationToken::new());
        let written = kept.write_private_note(cwd, branch, note).await;
        if written.is_err()
            && let Err(error) = kept.delete_local_branch(cwd, branch, true).await
        {
            tracing::warn!(%error, "could not remove a private branch that has no note");
        }
        written
    }

    /// The private repository whose commits `branch` holds (`source` is it, or
    /// `HEAD` of a detached checkout): by its note, because it follows, or its
    /// `pushRemote` names, a remote with a private address, or else by the look
    /// that a push of it to `target` gets, which also finds what git itself
    /// made from private work. That look is taken only where the repository has
    /// a private remote or a note. An empty name: it cannot be told whose.
    ///
    /// # Errors
    ///
    /// Only that it was cancelled. Where git cannot tell, the branch is private
    /// in a repository that has anything private, and not in another.
    pub async fn private_repository_of(
        &self,
        cwd: &Path,
        source: &str,
        branch: Option<&str>,
        target: Option<&str>,
    ) -> Result<Option<String>> {
        let unread = |error: &Error| {
            tracing::warn!(%error, "could not tell whether a branch is private");
        };
        let exec = Exec::new(OPERATION, cwd, ["remote", "-v"]).max_output(MAX_OUTPUT);
        let listed = match self.stdout(exec).await {
            Ok(listed) => listed,
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(error) => {
                unread(&error);
                return Ok(None);
            }
        };
        let mut remotes = remotes(&listed);
        let private_remote = remotes.values().any(|remote| remote.private().is_some());
        let args = ["config", "-z", "--get-regexp", Ways::WANTED];
        let exec = Exec::new(OPERATION, cwd, args)
            .allow_failure()
            .max_output(MAX_OUTPUT);
        let settings = match self.run_git(exec).await {
            // 1: no branch says anything.
            Ok(ran) if matches!(ran.exit_code, 0 | 1) => ran.stdout,
            Err(error) if error.is_cancelled() => return Err(error),
            failed => {
                if let Err(error) = failed {
                    unread(&error);
                }
                return Ok(private_remote.then(String::new));
            }
        };
        let ways = Ways::read(&settings, &mut remotes);
        let set = branch.map(|branch| [ways.pushed.get(branch), ways.followed.get(branch)]);
        let mut goes = set.into_iter().flatten().flatten();
        let said = branch.and_then(|branch| ways.noted.get(branch)).cloned();
        let said = said.or_else(|| {
            // `.` follows a local branch; else a name, or an address instead.
            goes.find_map(|goes| match remotes.get(goes) {
                Some(remote) => remote.private(),
                None => private_repository(goes),
            })
        });
        if said.is_some() {
            return Ok(said);
        }
        // What is pushed to a private one says nothing of what is public.
        let public = |name: &&str| {
            let remote = remotes.get(name);
            remote.is_none_or(|remote| remote.private().is_none())
        };
        let anything = private_remote || !ways.noted.is_empty();
        match self.look(cwd, source, branch, target.filter(public)).await {
            Ok(Look::Private { repository, .. }) => Ok(Some(repository.unwrap_or_default())),
            Ok(_) => Ok(None),
            Err(error) if error.is_cancelled() => Err(error),
            Err(error) => {
                unread(&error);
                Ok(anything.then(String::new))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::is_private_name;

    #[test]
    fn only_a_private_repository_in_plain_characters_is_a_note() {
        for name in ["acme/app.private", "a-b_c.d/E.f.private"] {
            assert!(is_private_name(name), "{name}");
        }
        for name in [
            "",
            "app.private",
            "acme/app",
            "acme/.private",
            "/app.private",
            "acme/a/app.private",
            "-acme/app.private",
            "acme.lock/app.private",
            "ac me/app.private",
            "acme/a..b.private",
            "acme/app.private\n",
        ] {
            assert!(!is_private_name(name), "{name}");
        }
        let long = format!("acme/{}.private", "a".repeat(200));
        assert!(!is_private_name(&long));
    }
}
