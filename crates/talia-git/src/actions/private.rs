//! Private commits stay private: the look before every push at what it would
//! make public. Upstream has none.
//!
//! A private pull request of TanStack Source has its commits in a repository of
//! its own, `owner/name.private`, beside the public `owner/name`. A checkout
//! has both as remotes, and a branch can hold commits of the first while a push
//! of it goes to the second. Such a push is refused; so is one where that
//! cannot be told. Only the user decides otherwise, by the branch's own
//! `pushRemote`. The branch that talia makes for such a pull request has a note
//! of it (`branch.<name>.talia-private`), which outlives the remote. A
//! repository with neither is not looked at.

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

/// The addresses of a remote, as its settings write them and as git resolves
/// them: `url.<base>.insteadOf` can put a private one behind a short name, and
/// the host behind a mirror.
#[derive(Default)]
struct Remote {
    written: Vec<String>,
    written_push: Vec<String>,
    fetch: Vec<String>,
    push: Vec<String>,
}

impl Remote {
    /// The private repository that is read or written under this name.
    fn private(&self) -> Option<String> {
        let mut urls = { self.written.iter() }
            .chain(&self.written_push)
            .chain(&self.fetch)
            .chain(&self.push);
        urls.find_map(|url| private_repository(url))
    }

    /// Whether all that is pushed to it stays in private repositories.
    fn takes_private(&self) -> bool {
        let written = match self.written_push.is_empty() {
            true => &self.written,
            false => &self.written_push,
        };
        let private = |urls: &[String]| {
            !urls.is_empty() && urls.iter().all(|url| private_repository(url).is_some())
        };
        private(written) || private(&self.push)
    }

    /// Whether what is fetched is one of `public`, repositories of the host.
    fn shows(&self, public: &BTreeSet<String>) -> bool {
        let shown = |urls: &[String]| {
            let of =
                |url: &String| repository_at_source(url).is_some_and(|it| public.contains(&it));
            !urls.is_empty() && urls.iter().all(of)
        };
        shown(&self.written) || shown(&self.fetch)
    }
}

/// Reads `git remote -v`.
fn remotes(listing: &str) -> BTreeMap<&str, Remote> {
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

/// What the settings of branches say of where they go.
#[derive(Default)]
struct Ways<'a> {
    pushed: HashMap<&'a str, &'a str>,
    followed: HashMap<&'a str, &'a str>,
    /// The private repository that talia made the branch from.
    noted: HashMap<&'a str, String>,
}

impl<'a> Ways<'a> {
    const WANTED: &'static str =
        r"^(branch\..*\.(remote|pushremote|talia-private)|remote\..*\.(url|pushurl))$";

    /// Reads what `git config -z --get-regexp` lists, the addresses into
    /// `remotes`.
    fn read(listing: &'a str, remotes: &mut BTreeMap<&'a str, Remote>) -> Self {
        let mut ways = Self::default();
        for (key, value) in listing.split('\0').filter_map(|it| it.split_once('\n')) {
            if let Some(key) = key.strip_prefix("remote.") {
                let (name, push) = match key.strip_suffix(".pushurl") {
                    Some(name) => (name, true),
                    None => (key.strip_suffix(".url").unwrap_or(key), false),
                };
                let remote = remotes.entry(name).or_default();
                match push {
                    true => remote.written_push.push(value.to_owned()),
                    false => remote.written.push(value.to_owned()),
                }
                continue;
            }
            let key = key.strip_prefix("branch.").unwrap_or(key);
            if let Some(name) = key.strip_suffix(".pushremote") {
                ways.pushed.insert(name, value);
            } else if let Some(name) = key.strip_suffix(".remote") {
                ways.followed.insert(name, value);
            } else if let Some(name) = key.strip_suffix(".talia-private") {
                ways.noted.insert(name, value.trim().to_ascii_lowercase());
            }
        }
        ways
    }
}

/// What is here of one private repository.
#[derive(Default)]
struct Held<'a> {
    /// The name it has as a remote, if it is one.
    remote: Option<&'a str>,
    commits: BTreeSet<&'a str>,
    /// The refs that point there, for their logs.
    refs: Vec<&'a str>,
}

/// Objects that say nothing: the empty file and the empty folder.
const EMPTY: [&str; 4] = [
    "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391",
    "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
    "473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813",
    "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321",
];

/// Whether an entry of a branch's log names the remote: "branch: Created from
/// acme/x", "merge refs/remotes/acme/x: Fast-forward".
fn names_remote(entry: &str, remote: &str) -> bool {
    let below = format!("{remote}/");
    entry.match_indices(&below).any(|(at, _)| {
        let before = entry.get(..at).and_then(|before| before.chars().last());
        before.is_none_or(|before| !before.is_alphanumeric() && !"-_.".contains(before))
    })
}

impl GitDriver {
    /// Refuses a push of `source` to the remote `target` (`None`: wherever git
    /// sends it) when it holds something that is known here only from a private
    /// repository, or when that cannot be told. Answers the commit that was
    /// looked at, which is then the one to push, and `None` in a repository
    /// that has nothing to do with a private one.
    ///
    /// Private is what the private repository's refs hold or held, and the
    /// local branches that go there: their commits, the files in them, and
    /// their commits written again (a rebase keeps author, time and subject).
    /// Public is what `target` has, or the public repository beside the private
    /// one.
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
    ) -> Result<Option<String>> {
        let listing = self.asked(cwd, &["remote", "-v"]).await?;
        let mut remotes = remotes(&listing);
        let has_private = |remotes: &BTreeMap<&str, Remote>| {
            remotes.values().any(|remote| remote.private().is_some())
        };
        let settings = Exec::new(
            OPERATION,
            cwd,
            ["config", "-z", "--get-regexp", Ways::WANTED],
        )
        .allow_failure()
        .max_output(MAX_OUTPUT);
        let settings = match self.run_git(settings).await {
            Ok(ran) if ran.exit_code == 0 => ran.stdout,
            // No branch says anything.
            Ok(ran) if ran.exit_code == 1 => String::new(),
            Err(error) if has_private(&remotes) || error.is_cancelled() => return Err(error),
            Ok(_) if has_private(&remotes) => {
                let detail = "The settings of the branches could not be read, so nothing was \
                              pushed: some may be private.";
                return Err(refuse(cwd, detail.to_owned()));
            }
            _ => return Ok(None),
        };
        let ways = Ways::read(&settings, &mut remotes);
        if !has_private(&remotes) && ways.noted.is_empty() {
            return Ok(None);
        }

        let to = target.and_then(|target| remotes.get(target));
        // Where a push there ends, when that is private.
        let safe = match (target, to) {
            (_, Some(remote)) if remote.takes_private() => remote.private(),
            (Some(target), None) => private_repository(target),
            _ => None,
        };
        let published = to.is_some_and(|remote| remote.private().is_some() && safe.is_none());
        // The user says it of this branch, or the pull request it is of.
        let own = branch.and_then(|branch| ways.pushed.get(branch)).copied();
        if own.is_some() && own == target && !published {
            return Ok(None);
        }

        let commit = format!("{source}^{{commit}}");
        let commit = ["rev-parse", "--verify", "--quiet", &commit];
        let commit = Exec::new(OPERATION, cwd, commit).allow_failure();
        let commit = self.run_git(commit).await?;
        match commit.exit_code {
            0 => {}
            // Nothing is committed yet, so there is nothing to push.
            1 => return Ok(None),
            _ => {
                let detail = format!("{source} could not be read, so nothing was pushed.");
                return Err(refuse(cwd, detail));
            }
        }
        let commit = commit.stdout.trim().to_owned();

        let format = "--format=%(objectname) %(refname)";
        let listing = ["for-each-ref", format, "refs/heads", "refs/remotes"];
        let refs = self.asked(cwd, &listing).await?;
        let (public, private) = sorted(&refs, &remotes, &ways, target, safe.as_deref());
        let tip = BTreeSet::from([commit.as_str()]);
        if self.beyond(cwd, &tip, &public).await?.is_empty() {
            return Ok(Some(commit));
        }

        // What the branch is and was.
        let log = match branch.filter(|name| source == format!("refs/heads/{name}")) {
            Some(_) => {
                let format = "--format=%H%x00%gs";
                let args = ["log", "-g", format, "--end-of-options", source, "--"];
                self.asked(cwd, &args).await?
            }
            None => String::new(),
        };
        let log: Vec<(&str, &str)> = log.lines().filter_map(|it| it.split_once('\0')).collect();
        let mut was = tip.clone();
        was.extend(log.iter().map(|(commit, _)| *commit));
        let ever = self.beyond(cwd, &was, &public).await?;
        let ever = Commits::read(&ever);
        // When it was at a public commit, as after a reset, nothing from before
        // is in it.
        let log: Vec<_> = { log.into_iter() }
            .take_while(|(commit, _)| ever.ids.contains(commit))
            .collect();
        let mut was = tip.clone();
        was.extend(log.iter().map(|(commit, _)| *commit));
        let was = self.beyond(cwd, &was, &public).await?;
        let was = Commits::read(&was);
        let files = self.objects(cwd, &tip, &public).await?;
        let files: HashSet<&str> = files.lines().filter_map(object).collect();

        for (repository, held) in private {
            let named = held
                .remote
                .is_some_and(|remote| log.iter().any(|(_, entry)| names_remote(entry, remote)));
            let is_private = named || {
                let logged = self.logged(cwd, &held.refs).await?;
                let mut commits = held.commits;
                commits.extend(logged.lines());
                let theirs = self.beyond(cwd, &commits, &public).await?;
                let theirs = Commits::read(&theirs);
                !theirs.ids.is_disjoint(&was.ids) || !theirs.written.is_disjoint(&was.written) || {
                    let theirs = self.objects(cwd, &commits, &public).await?;
                    theirs
                        .lines()
                        .filter_map(object)
                        .any(|id| files.contains(id))
                }
            };
            if is_private {
                let from = held.remote.filter(|name| remotes[name].takes_private());
                let detail = refused(branch, target, repository.as_deref(), from);
                return Err(refuse(cwd, detail));
            }
        }
        Ok(Some(commit))
    }

    async fn asked(&self, cwd: &Path, args: &[&str]) -> Result<String> {
        let exec = Exec::new(OPERATION, cwd, args).max_output(MAX_OUTPUT);
        self.stdout(exec).await
    }

    async fn walked(
        &self,
        cwd: &Path,
        args: &[&str],
        from: &BTreeSet<&str>,
        public: &BTreeSet<&str>,
    ) -> Result<String> {
        if from.is_empty() {
            return Ok(String::new());
        }
        let from = from.iter().map(|commit| format!("{commit}\n"));
        let public = public.iter().map(|commit| format!("^{commit}\n"));
        let revisions: String = from.chain(public).collect();
        let listing = Exec::new(OPERATION, cwd, args)
            .stdin(revisions.as_bytes())
            .max_output(MAX_OUTPUT);
        self.stdout(listing).await
    }

    /// The commits of `from` that `public` does not have, as [`Commits`] reads
    /// them.
    async fn beyond(
        &self,
        cwd: &Path,
        from: &BTreeSet<&str>,
        public: &BTreeSet<&str>,
    ) -> Result<String> {
        let format = "--format=%H%x00%ae%x00%at%x00%s";
        let args = ["rev-list", format, "--stdin"];
        self.walked(cwd, &args, from, public).await
    }

    /// The files and folders of those commits. What a partial clone lacks is
    /// not asked for.
    async fn objects(
        &self,
        cwd: &Path,
        from: &BTreeSet<&str>,
        public: &BTreeSet<&str>,
    ) -> Result<String> {
        let args = ["rev-list", "--objects", "--missing=allow-any", "--stdin"];
        self.walked(cwd, &args, from, public).await
    }

    /// Where `refs` pointed before, as far as git kept it.
    async fn logged(&self, cwd: &Path, refs: &[&str]) -> Result<String> {
        if refs.is_empty() {
            return Ok(String::new());
        }
        let refs: String = refs.iter().map(|name| format!("{name}\n")).collect();
        let listing = Exec::new(OPERATION, cwd, ["rev-list", "-g", "--stdin"])
            .stdin(refs.as_bytes())
            .max_output(MAX_OUTPUT);
        self.stdout(listing).await
    }
}

/// The id in a line of `rev-list --objects`, unless it is of nothing.
fn object(line: &str) -> Option<&str> {
    let id = line.split(' ').next()?;
    (!id.is_empty() && !EMPTY.contains(&id)).then_some(id)
}

/// Commits, and what stays of one that is written again.
#[derive(Default)]
struct Commits<'a> {
    ids: HashSet<&'a str>,
    written: HashSet<&'a str>,
}

impl<'a> Commits<'a> {
    fn read(listing: &'a str) -> Self {
        let mut commits = Self::default();
        // Each has a line `commit <id>` before its own.
        for (id, written) in listing.lines().filter_map(|line| line.split_once('\0')) {
            commits.ids.insert(id);
            commits.written.insert(written);
        }
        commits
    }
}

type Private<'a> = BTreeMap<Option<String>, Held<'a>>;

/// What the refs of a repository (`<commit> <name>`, a line each) show to be
/// public, and what to be private somewhere else than `safe`. Without a name
/// are refs of a remote there is no more: whose they were cannot be told.
fn sorted<'a>(
    refs: &'a str,
    remotes: &BTreeMap<&'a str, Remote>,
    ways: &Ways<'a>,
    target: Option<&str>,
    safe: Option<&str>,
) -> (BTreeSet<&'a str>, Private<'a>) {
    let mut private = Private::new();
    for (name, remote) in remotes {
        if let Some(repository) = remote.private() {
            private.entry(Some(repository)).or_default().remote = Some(*name);
        }
    }
    let beside: BTreeSet<String> = { private.keys().flatten() }
        .chain(ways.noted.values())
        .filter_map(|repository| repository.strip_suffix(".private"))
        .map(str::to_owned)
        .collect();
    let shows_public = |name: &str| {
        let Some(remote) = remotes.get(name) else {
            return false;
        };
        (Some(name) == target && (safe.is_some() || remote.private().is_none()))
            || remote.shows(&beside)
    };
    let mut public = BTreeSet::new();
    let mut found: Vec<(Option<String>, &str, &str)> = Vec::new();
    for (commit, name) in refs.lines().filter_map(|line| line.split_once(' ')) {
        if let Some(local) = name.strip_prefix("refs/heads/") {
            let noted = ways.noted.get(local);
            let goes = ways.pushed.get(local);
            let goes = goes.or_else(|| ways.followed.get(local).filter(|to| **to != "."));
            let from = match goes.map(|goes| (goes, remotes.get(goes))) {
                Some((_, Some(remote))) => match remote.private() {
                    Some(repository) => Some(repository),
                    // The user sends it there.
                    None if ways.pushed.contains_key(local) => continue,
                    None => noted.cloned(),
                },
                // An address instead of a name.
                Some((url, None)) if url.contains([':', '/']) => {
                    // Also behind a short name of `insteadOf` or of ssh.
                    let bare = url.trim_end_matches('/').to_ascii_lowercase();
                    let bare = bare.strip_suffix(".git").unwrap_or(&bare).to_owned();
                    let known = private
                        .keys()
                        .flatten()
                        .find(|it| bare.ends_with(it.as_str()));
                    private_repository(url)
                        .or_else(|| noted.cloned())
                        .or_else(|| known.cloned())
                }
                Some((_, None)) => {
                    found.push((noted.cloned(), commit, name));
                    continue;
                }
                None => noted.cloned(),
            };
            if from.is_some() {
                found.push((from, commit, name));
            }
            continue;
        }
        let below = name.strip_prefix("refs/remotes/").unwrap_or(name);
        match remote_of(remotes, below) {
            Some(remote) if shows_public(remote) => {
                public.insert(commit);
            }
            Some(remote) => {
                if let Some(repository) = remotes[remote].private() {
                    found.push((Some(repository), commit, name));
                }
            }
            None => found.push((None, commit, name)),
        }
    }
    for (repository, commit, name) in found {
        let held = private.entry(repository).or_default();
        held.commits.insert(commit);
        held.refs.push(name);
    }
    private.retain(|repository, _| safe.is_none() || repository.as_deref() != safe);
    (public, private)
}

fn refuse(cwd: &Path, detail: String) -> Error {
    Error::from(GitCommandError {
        argument_count: Some(1),
        ..refusal(OPERATION, "git", cwd, detail)
    })
}

/// A word of a shell command.
fn quoted(word: &str) -> String {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-_./".contains(&byte);
    match !word.starts_with('-') && word.bytes().all(plain) {
        true => word.to_owned(),
        false => format!("'{}'", word.replace('\'', r"'\''")),
    }
}

/// What a person reads. `from`: the remote that `repository` can be pushed to.
fn refused(
    branch: Option<&str>,
    target: Option<&str>,
    repository: Option<&str>,
    from: Option<&str>,
) -> String {
    let what = branch.map_or_else(|| "This checkout".to_owned(), |name| format!("\"{name}\""));
    let whose = repository.map_or_else(
        || "of a private repository".to_owned(),
        |repository| format!("of the private repository {repository}"),
    );
    let place = target.map_or_else(String::new, |target| format!(" to {target}"));
    let mut said = format!("{what} holds, or may hold, work {whose}. Nothing was pushed{place}.");
    if let Some(branch) = branch {
        let key = quoted(&format!("branch.{branch}.pushRemote"));
        let set = |remote: &str| format!("`git config {key} {}`", quoted(remote));
        if let Some(from) = from {
            said += &format!(" To push it to the private repository, run {}.", set(from));
        }
        if let Some(target) = target {
            said += &format!(" If it may be seen at {target}, run {}.", set(target));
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
    fn a_log_names_a_remote_only_as_a_whole_word() {
        for (entry, named) in [
            ("branch: Created from acme/feature/8", true),
            ("merge refs/remotes/acme/x: Fast-forward", true),
            ("branch: Created from my-acme/x", false),
            ("commit: the acme/ folder", true),
            ("commit: acme", false),
        ] {
            assert_eq!(names_remote(entry, "acme"), named, "{entry}");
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
