//! Private commits stay private: the look before every push at what it would
//! make public. Upstream has none.
//!
//! A private pull request of TanStack Source has its commits in a repository of
//! its own, `owner/name.private`, beside the public `owner/name`. A checkout
//! has both as remotes, and a branch can hold commits of the first while a push
//! of it goes to the second. Such a push is refused; so is one where that
//! cannot be told. Only the user decides otherwise, by the branch's own
//! `pushRemote`. A repository without such a remote is not looked at.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use crate::core::Exec;
use crate::driver::GitDriver;
use crate::error::{Error, GitCommandError, Result};

use super::refusal;

const OPERATION: &str = "GitVcsDriver.pushCurrentBranch.keepPrivate";
/// The host with private repositories beside public ones.
const HOST: &str = "source.tanstack.com";
/// More than this of refs or commits is an error, and so not pushed.
const MAX_OUTPUT: usize = 64 * 1024 * 1024;

/// `owner/name` of an address at TanStack Source, in lower case and without
/// what its spellings differ in.
fn repository_at_source(url: &str) -> Option<String> {
    let url = url.trim().to_ascii_lowercase();
    let (host, path) = match url.split_once("://") {
        Some((_, rest)) => rest.split_once('/')?,
        // `git@host:owner/name`
        None => url.split_once(':')?,
    };
    let host = host.rsplit('@').next().unwrap_or(host);
    let host = host.split(':').next().unwrap_or(host);
    if host.trim_end_matches('.') != HOST {
        return None;
    }
    let path = path.split(['?', '#']).next().unwrap_or(path);
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    Some(path.trim_start_matches('@').to_owned())
}

/// The private repository at `url`, if that is one.
pub(super) fn private_repository(url: &str) -> Option<String> {
    repository_at_source(url).filter(|repository| repository.ends_with(".private"))
}

/// A remote as git resolves it.
#[derive(Default)]
pub(super) struct Remote {
    fetch: Vec<String>,
    push: Vec<String>,
}

impl Remote {
    /// The private repository that is read or written under this name.
    pub(super) fn private(&self) -> Option<String> {
        let mut urls = self.fetch.iter().chain(&self.push);
        urls.find_map(|url| private_repository(url))
    }

    /// Whether all that is pushed to it stays in private repositories.
    fn takes_private(&self) -> bool {
        !self.push.is_empty()
            && self
                .push
                .iter()
                .all(|url| private_repository(url).is_some())
    }
}

/// Reads `git remote -v`.
pub(super) fn remotes(listing: &str) -> BTreeMap<&str, Remote> {
    let mut remotes: BTreeMap<&str, Remote> = BTreeMap::new();
    for (name, rest) in listing.lines().filter_map(|line| line.split_once('\t')) {
        let remote = remotes.entry(name).or_default();
        // A partial clone's filter follows the word in brackets.
        if let Some((url, _)) = rest.rsplit_once(" (fetch)") {
            remote.fetch.push(url.to_owned());
        } else if let Some((url, _)) = rest.rsplit_once(" (push)") {
            remote.push.push(url.to_owned());
        }
    }
    remotes
}

/// The remote that a ref below `refs/remotes` is of. One remote's name can be
/// the beginning of another's, so the longest counts.
fn remote_of<'a>(remotes: &BTreeMap<&'a str, Remote>, below: &str) -> Option<&'a str> {
    let mut rest = below;
    while let Some((name, _)) = rest.rsplit_once('/') {
        if let Some((known, _)) = remotes.get_key_value(name) {
            return Some(known);
        }
        rest = name;
    }
    None
}

/// Where refs of one origin point, and the refs themselves, for their logs.
#[derive(Default)]
struct Held<'a> {
    commits: BTreeSet<&'a str>,
    refs: Vec<&'a str>,
}

impl GitDriver {
    /// Refuses a push of `source` to the remote `target` (`None`: wherever git
    /// sends it) when it holds a commit that is known here only from a private
    /// repository: from its refs, from a local branch that goes there, or from
    /// what either was before. What `target` or the public repository beside
    /// the private one has is public.
    ///
    /// # Errors
    ///
    /// The refusal, which says what to do, or what kept git from telling.
    pub async fn refuse_private_commits(
        &self,
        cwd: &Path,
        source: &str,
        branch: Option<&str>,
        target: Option<&str>,
    ) -> Result<()> {
        let listing = self.asked(cwd, &["remote", "-v"]).await?;
        let remotes = remotes(&listing);
        if remotes.values().all(|remote| remote.private().is_none()) {
            return Ok(());
        }

        let wanted = r"^branch\..*\.(remote|pushremote)$";
        let settings = Exec::new(OPERATION, cwd, ["config", "-z", "--get-regexp", wanted])
            .allow_failure()
            .max_output(MAX_OUTPUT);
        let settings = self.stdout(settings).await?;
        let mut pushed = HashMap::new();
        let mut followed = HashMap::new();
        for (key, value) in settings.split('\0').filter_map(|it| it.split_once('\n')) {
            let key = key.strip_prefix("branch.").unwrap_or(key);
            if let Some(name) = key.strip_suffix(".pushremote") {
                pushed.insert(name, value);
            } else if let Some(name) = key.strip_suffix(".remote") {
                followed.insert(name, value);
            }
        }
        // The user, or the pull request it is of, says it of this branch.
        let own = branch.and_then(|branch| pushed.get(branch));
        if own.is_some() && own.copied() == target {
            return Ok(());
        }

        let safe = target.filter(|target| match remotes.get(target) {
            Some(remote) => remote.takes_private(),
            None => private_repository(target).is_some(),
        });
        let public: BTreeSet<String> = remotes
            .values()
            .filter_map(Remote::private)
            .filter_map(|private| Some(private.strip_suffix(".private")?.to_owned()))
            .collect();
        let is_public = |name: &str| {
            let Some(remote) = remotes.get(name) else {
                return false;
            };
            // The refs are of what is fetched.
            let shows = |url: &String| {
                repository_at_source(url).is_some_and(|repository| public.contains(&repository))
            };
            let target = Some(name) == target && (safe.is_some() || remote.private().is_none());
            target || (!remote.fetch.is_empty() && remote.fetch.iter().all(shows))
        };

        let format = "--format=%(objectname) %(refname)";
        let listing = ["for-each-ref", format, "refs/heads", "refs/remotes"];
        let refs = self.asked(cwd, &listing).await?;
        let mut known: BTreeSet<&str> = BTreeSet::new();
        let mut private: BTreeMap<Option<&str>, Held<'_>> = BTreeMap::new();
        for (commit, name) in refs.lines().filter_map(|line| line.split_once(' ')) {
            let from = if let Some(local) = name.strip_prefix("refs/heads/") {
                match pushed.get(local).or_else(|| followed.get(local)) {
                    // Nowhere, or it follows a local branch.
                    None | Some(&".") => continue,
                    Some(goes) => match remotes.get_key_value(goes) {
                        Some((name, _)) => Some(*name),
                        // An address instead of a name.
                        None if goes.contains([':', '/']) && private_repository(goes).is_none() => {
                            continue;
                        }
                        None => None,
                    },
                }
            } else {
                let below = name.strip_prefix("refs/remotes/").unwrap_or(name);
                let from = remote_of(&remotes, below);
                if from.is_some_and(is_public) {
                    known.insert(commit);
                    continue;
                }
                from
            };
            // A ref of no remote there is: whose it was cannot be told.
            let is_private = from.is_none_or(|name| remotes[name].private().is_some());
            if is_private && (from.is_none() || from != safe) {
                let held = private.entry(from).or_default();
                held.commits.insert(commit);
                held.refs.push(name);
            }
        }

        let source = format!("{source}^{{commit}}");
        let source = Exec::new(
            OPERATION,
            cwd,
            ["rev-parse", "--verify", "--quiet", &source],
        )
        .allow_failure();
        let source = self.stdout(source).await?;
        // Nothing is committed yet, so there is nothing to push.
        if source.trim().is_empty() {
            return Ok(());
        }
        let ours = BTreeSet::from([source.trim()]);
        let ours = self.beyond(cwd, &ours, &known).await?;
        let ours: HashSet<&str> = ours.lines().collect();
        if ours.is_empty() {
            return Ok(());
        }
        for (from, held) in private {
            let logged = self.logged(cwd, &held.refs).await?;
            let mut commits = held.commits;
            commits.extend(logged.lines());
            let commits = self.beyond(cwd, &commits, &known).await?;
            if commits.lines().any(|commit| ours.contains(commit)) {
                let detail = refused(branch, target, from, from.map(|name| &remotes[name]));
                return Err(Error::from(GitCommandError {
                    argument_count: Some(1),
                    ..refusal(OPERATION, "git", cwd, detail)
                }));
            }
        }
        Ok(())
    }

    async fn asked(&self, cwd: &Path, args: &[&str]) -> Result<String> {
        let exec = Exec::new(OPERATION, cwd, args).max_output(MAX_OUTPUT);
        self.stdout(exec).await
    }

    /// The commits of `from` that `known` does not have, a line each.
    async fn beyond(
        &self,
        cwd: &Path,
        from: &BTreeSet<&str>,
        known: &BTreeSet<&str>,
    ) -> Result<String> {
        let from = from.iter().map(|commit| format!("{commit}\n"));
        let known = known.iter().map(|commit| format!("^{commit}\n"));
        let revisions: String = from.chain(known).collect();
        let listing = Exec::new(OPERATION, cwd, ["rev-list", "--stdin"])
            .stdin(revisions.as_bytes())
            .max_output(MAX_OUTPUT);
        self.stdout(listing).await
    }

    /// Where `refs` pointed before, as far as git kept it.
    async fn logged(&self, cwd: &Path, refs: &[&str]) -> Result<String> {
        let refs: String = refs.iter().map(|name| format!("{name}\n")).collect();
        let listing = Exec::new(OPERATION, cwd, ["rev-list", "-g", "--stdin"])
            .stdin(refs.as_bytes())
            .max_output(MAX_OUTPUT);
        self.stdout(listing).await
    }
}

/// What a person reads.
fn refused(
    branch: Option<&str>,
    target: Option<&str>,
    from: Option<&str>,
    remote: Option<&Remote>,
) -> String {
    let what = branch.map_or_else(|| "This checkout".to_owned(), |name| format!("\"{name}\""));
    let whose = match remote.and_then(Remote::private) {
        Some(repository) => format!("commits of the private repository {repository}"),
        None => "commits that may be of a private repository".to_owned(),
    };
    let place = target.map_or_else(String::new, |target| format!(" to {target}"));
    let mut said = format!("{what} holds {whose}, so nothing was pushed{place}.");
    if let Some(branch) = branch {
        let set = |remote: &str| format!("`git config branch.{branch}.pushRemote {remote}`");
        if let Some(from) = from {
            said += &format!(" To push it to the private repository, run {}.", set(from));
        }
        if let Some(target) = target {
            said += &format!(
                " If its commits may be seen at {target}, run {}.",
                set(target)
            );
        }
    }
    said
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_private_repository_is_known_by_every_spelling_of_its_address() {
        for (url, private) in [
            ("https://source.tanstack.com/@acme/app.private.git", true),
            ("https://source.tanstack.com/Acme/App.private/", true),
            (
                "https://name:word@SOURCE.tanstack.com:443/@acme/app.private",
                true,
            ),
            ("ssh://git@source.tanstack.com/acme/app.private.git", true),
            ("git@source.tanstack.com:acme/app.private.git", true),
            ("https://source.tanstack.com/@acme/app.git", false),
            ("https://source.tanstack.com/@acme/private", false),
            ("https://source.tanstack.com.example.com/a/b.private", false),
            ("https://github.com/acme/app.private.git", false),
            ("/srv/source.tanstack.com/app.private", false),
        ] {
            assert_eq!(private_repository(url).is_some(), private, "{url}");
        }
    }

    #[test]
    fn a_ref_is_of_the_remote_with_the_longest_name() {
        let listing = "acme\tx (fetch)\nacme/private\ty (fetch) [blob:none]\n";
        let remotes = remotes(listing);
        assert_eq!(remotes["acme/private"].fetch, ["y"]);
        for (below, remote) in [
            ("acme/main", Some("acme")),
            ("acme/private/main", Some("acme/private")),
            ("acme/private/a/b", Some("acme/private")),
            ("gone/main", None),
        ] {
            assert_eq!(remote_of(&remotes, below), remote, "{below}");
        }
    }
}
