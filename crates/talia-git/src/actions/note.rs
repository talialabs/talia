//! `branch.<name>.talia-private = owner/name.private`: a branch with this note
//! holds commits of a private repository, also where no remote of it is left.
//! The note goes along to what talia makes from such a branch. Upstream has
//! none.

use std::collections::HashMap;
use std::path::Path;

use tokio_util::sync::CancellationToken;

use crate::core::Exec;
use crate::driver::GitDriver;
use crate::error::{Error, Result};
use crate::text::ascii_trim;

use super::private::{private_repository, remotes};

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

/// What a `config -z --get-regexp` of branch settings printed, by branch and
/// variable.
fn settings(listing: &str) -> HashMap<(&str, &str), &str> {
    let records = listing
        .split('\0')
        .filter_map(|it| it.split_once('\n'))
        .filter_map(|(key, value)| {
            let (branch, variable) = key.strip_prefix("branch.")?.rsplit_once('.')?;
            Some(((branch, variable), value))
        });
    records.collect()
}

impl GitDriver {
    async fn branch_settings(&self, cwd: &Path, variables: &str) -> Result<String> {
        let wanted = format!(r"^branch\..*\.({variables})$");
        let args = ["config", "-z", "--get-regexp", &wanted];
        let exec = Exec::new(OPERATION, cwd, args).allow_failure();
        self.stdout(exec).await
    }

    /// The note of the local branch that `start` is, if it is one and has one.
    /// Where git cannot tell, there is none: in a repository without notes no
    /// branch may fail for this.
    pub(crate) async fn note_of_start(&self, cwd: &Path, start: &str) -> Result<Option<String>> {
        let read = async {
            let listing = self.branch_settings(cwd, "talia-private").await?;
            let notes = settings(&listing);
            if notes.is_empty() {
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
            let note = branch.and_then(|branch| notes.get(&(branch, "talia-private")));
            Ok::<_, Error>(note.map(|note| (*note).to_owned()))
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

    /// Gives the branch just made the note of what it was made from. A branch
    /// that cannot have it goes again: git could publish it.
    pub(crate) async fn keep_note(&self, cwd: &Path, branch: &str, note: &str) -> Result<()> {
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

    /// The private repository whose commits the first of `branches` that says
    /// so holds: by its note, or because it follows, or its `pushRemote`
    /// names, a remote with a private address.
    ///
    /// # Errors
    ///
    /// When git cannot tell.
    pub async fn private_repository_of(
        &self,
        cwd: &Path,
        branches: &[&str],
    ) -> Result<Option<String>> {
        let listing = self
            .branch_settings(cwd, "talia-private|remote|pushremote")
            .await?;
        let settings = settings(&listing);
        let noted = |branch: &&str| settings.get(&(*branch, "talia-private")).copied();
        if let Some(note) = branches.iter().find_map(noted) {
            return Ok(Some(note.to_owned()));
        }
        let goes: Vec<&str> = branches
            .iter()
            .flat_map(|branch| {
                ["pushremote", "remote"]
                    .into_iter()
                    .filter_map(|variable| settings.get(&(*branch, variable)).copied())
            })
            // It follows a local branch.
            .filter(|remote| *remote != ".")
            .collect();
        if goes.is_empty() {
            return Ok(None);
        }
        let exec = Exec::new(OPERATION, cwd, ["remote", "-v"]);
        let listing = self.stdout(exec).await?;
        let remotes = remotes(&listing);
        Ok(goes.into_iter().find_map(|goes| match remotes.get(goes) {
            Some(remote) => remote.private(),
            // An address instead of a name.
            None => private_repository(goes),
        }))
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
