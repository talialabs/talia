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

use crate::change_requests::free_remote_name;
use crate::core::Exec;
use crate::driver::GitDriver;
use crate::error::{Error, GitCommandError, Result};

use super::refusal;

const OPERATION: &str = "GitVcsDriver.pushCurrentBranch.keepPrivate";
/// Of a refusal, whose words are for a person; not of a command that failed.
const REFUSAL: &str = "GitVcsDriver.pushCurrentBranch.refusePrivate";
/// The host with private repositories beside public ones.
const HOST: &str = "source.tanstack.com";
/// More than this of refs or commits is an error, and so not pushed.
pub(super) const MAX_OUTPUT: usize = 64 * 1024 * 1024;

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
pub(super) struct Remote {
    written: Vec<String>,
    written_push: Vec<String>,
    fetch: Vec<String>,
    push: Vec<String>,
    /// The refs that a fetch from it writes, as its settings name them.
    into: Vec<String>,
}

impl Remote {
    /// The private repository that is read or written under this name.
    pub(super) fn private(&self) -> Option<String> {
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

/// The remote that a ref of `refs/remotes` is of: the one whose fetches write
/// it or the one it is named after, the closest pattern or the longest name
/// first, and a private one before another.
fn remote_of<'a>(remotes: &BTreeMap<&'a str, Remote>, full: &str) -> Option<&'a str> {
    let written = remotes.iter().flat_map(|(name, remote)| {
        let closest = remote
            .into
            .iter()
            .filter_map(|into| match into.split_once('*') {
                Some((before, after)) => {
                    let rest = full.strip_prefix(before)?;
                    rest.ends_with(after).then_some(before.len())
                }
                None => (into == full).then_some(full.len()),
            });
        // One without a pattern keeps the refs below its name.
        let named = full.strip_prefix("refs/remotes/");
        let named = named.and_then(|below| below.strip_prefix(*name)?.strip_prefix('/'));
        let named = named.map(|rest| full.len() - rest.len());
        let closest = closest.chain(named);
        closest.map(|length| (length, remote.private().is_some(), *name))
    });
    written.max().map(|(_, _, name)| name)
}

/// What the settings of branches say of where they go.
#[derive(Default)]
pub(super) struct Ways<'a> {
    pub(super) pushed: HashMap<&'a str, &'a str>,
    pub(super) followed: HashMap<&'a str, &'a str>,
    /// The private repository that talia made the branch from.
    pub(super) noted: HashMap<&'a str, String>,
}

impl<'a> Ways<'a> {
    pub(super) const WANTED: &'static str =
        r"^(branch\..*\.(remote|pushremote|talia-private)|remote\..*\.(url|pushurl|fetch))$";

    /// Reads what `git config -z --get-regexp` lists, the addresses into
    /// `remotes`.
    pub(super) fn read(listing: &'a str, remotes: &mut BTreeMap<&'a str, Remote>) -> Self {
        let mut ways = Self::default();
        for (key, value) in listing.split('\0').filter_map(|it| it.split_once('\n')) {
            if let Some(key) = key.strip_prefix("remote.") {
                if let Some(name) = key.strip_suffix(".fetch") {
                    let into = value.split_once(':').map(|(_, into)| into.to_owned());
                    // One without an address is no remote.
                    if let Some(remote) = remotes.get_mut(name) {
                        remote.into.extend(into);
                    }
                    continue;
                }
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

/// An entry of a branch's log: what the branch was then, and why.
struct Entry<'a> {
    commit: &'a str,
    parents: Vec<&'a str>,
    said: &'a str,
}

impl<'a> Entry<'a> {
    /// Reads a line of `%H%x00%P%x00%gs`.
    fn read(line: &'a str) -> Option<Self> {
        let mut parts = line.splitn(3, '\0');
        Some(Self {
            commit: parts.next()?,
            parents: parts.next()?.split(' ').collect(),
            said: parts.next()?,
        })
    }

    /// Whether git says that the branch took something from the remote here:
    /// "branch: Created from acme/x", "merge refs/remotes/acme/x: Fast-forward",
    /// "pull acme x: Fast-forward". A commit's own words say nothing.
    fn names(&self, remote: &str, repository: Option<&str>) -> bool {
        let (did, what) = self.said.split_once(": ").unwrap_or((self.said, ""));
        let verb = did.split(' ').next().unwrap_or(did);
        let url =
            |word: &str| repository.is_some() && private_repository(word).as_deref() == repository;
        let place = match verb {
            "branch" | "reset" => what,
            "merge" => did,
            // The options, then the remote, then what is asked of it.
            "pull" | "fetch" => {
                let mut words = did.split(' ').skip(1);
                let from = words.find(|word| !word.starts_with('-'));
                return from.is_some_and(|from| from == remote || url(from));
            }
            "commit" if did == "commit (merge)" && what.starts_with("Merge ") => what,
            _ => return false,
        };
        place.split(' ').skip(1).any(|word| {
            let word = word.trim_matches(['\'', '"', ',']);
            let word = word.strip_prefix("refs/").unwrap_or(word);
            let word = word.strip_prefix("remotes/").unwrap_or(word);
            let below = word.strip_prefix(remote);
            below.is_some_and(|below| below.starts_with('/')) || url(word)
        })
    }

    /// What such an entry added to the branch.
    fn brought(&self) -> Vec<&'a str> {
        // "pull --rebase acme x (finish): refs/heads/mine onto <commit>"
        if let Some((_, end)) = self.said.split_once(" (finish): ")
            && let Some((_, onto)) = end.rsplit_once(" onto ")
        {
            return vec![onto];
        }
        let merges = ["merge ", "pull ", "commit (merge)"];
        let merges = merges.iter().any(|verb| self.said.starts_with(verb));
        if merges && self.parents.len() > 1 && !self.said.ends_with(": Fast-forward") {
            return self.parents.get(1..).unwrap_or_default().to_vec();
        }
        vec![self.commit]
    }
}

/// The entries, the newest first, of what is still in the branch, as far as the
/// log tells. What a reset took away is left out, and nothing is read beyond a
/// commit that is public.
fn kept<'l, 'a>(log: &'l [Entry<'a>], private: &HashSet<&str>) -> Vec<&'l Entry<'a>> {
    let mut kept = Vec::new();
    let mut at = 0;
    while let Some(entry) = log.get(at)
        && private.contains(entry.commit)
    {
        kept.push(entry);
        at += 1;
        if entry.said.starts_with("reset: ") {
            let back = { log.iter().skip(at) }.position(|older| older.commit == entry.commit);
            at = back.map_or(log.len(), |back| at + back);
        }
    }
    kept
}

/// What a look finds in what a push would send.
pub(super) enum Look {
    /// Nothing there has to do with a private repository, or nothing is
    /// committed.
    Ordinary,
    /// Looked at and public: this commit.
    Public(String),
    /// It holds, or may hold, work of a private repository; `None` where it
    /// cannot be told whose. `from`: the remote that one can be pushed to.
    Private {
        repository: Option<String>,
        from: Option<String>,
    },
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
        match self.look(cwd, source, branch, target).await? {
            Look::Ordinary => Ok(None),
            Look::Public(commit) => Ok(Some(commit)),
            Look::Private { repository, from } => {
                let repository = repository.as_deref();
                let detail = refused(branch, target, repository, from.as_deref());
                Err(refuse(cwd, detail))
            }
        }
    }

    /// The look of [`Self::refuse_private_commits`], which also serves a move
    /// that asks what a branch holds.
    ///
    /// # Errors
    ///
    /// What kept git from telling.
    pub(super) async fn look(
        &self,
        cwd: &Path,
        source: &str,
        branch: Option<&str>,
        target: Option<&str>,
    ) -> Result<Look> {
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
            _ => return Ok(Look::Ordinary),
        };
        let ways = Ways::read(&settings, &mut remotes);
        if !has_private(&remotes) && ways.noted.is_empty() {
            return Ok(Look::Ordinary);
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
            return Ok(Look::Ordinary);
        }

        let commit = format!("{source}^{{commit}}");
        let commit = ["rev-parse", "--verify", "--quiet", &commit];
        let commit = Exec::new(OPERATION, cwd, commit).allow_failure();
        let commit = self.run_git(commit).await?;
        match commit.exit_code {
            0 => {}
            // Nothing is committed yet, so there is nothing to push.
            1 => return Ok(Look::Ordinary),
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
            return Ok(Look::Public(commit));
        }

        // What the branch is and was.
        let log = match branch.filter(|name| source == format!("refs/heads/{name}")) {
            Some(_) => {
                let format = "--format=%H%x00%P%x00%gs";
                let args = ["log", "-g", format, "--end-of-options", source, "--"];
                self.asked(cwd, &args).await?
            }
            None => String::new(),
        };
        let log: Vec<Entry> = log.lines().filter_map(Entry::read).collect();
        let mut was = tip.clone();
        was.extend(log.iter().map(|entry| entry.commit));
        let ever = self.beyond(cwd, &was, &public).await?;
        let ever = Commits::read(&ever);
        let kept = kept(&log, &ever.ids);
        let mut was = tip.clone();
        was.extend(kept.iter().map(|entry| entry.commit));
        let was = self.beyond(cwd, &was, &public).await?;
        let was = Commits::read(&was);
        // Slow where nothing is known to be public, so asked for last.
        let mut files: Option<String> = None;

        for (repository, held) in private {
            // What the branch took from there, unless that is public.
            let took = |entry: &Entry| {
                let named = |remote| entry.names(remote, repository.as_deref());
                held.remote.is_some_and(named)
                    && entry
                        .brought()
                        .iter()
                        .any(|commit| ever.ids.contains(commit))
            };
            let is_private = kept.iter().any(|entry| took(entry)) || {
                let logged = self.logged(cwd, &held.refs).await?;
                let mut commits = held.commits;
                commits.extend(logged.lines());
                let theirs = self.beyond(cwd, &commits, &public).await?;
                let theirs = Commits::read(&theirs);
                !theirs.ids.is_disjoint(&was.ids) || !theirs.written.is_disjoint(&was.written) || {
                    // Before a reset the branch may have held what it holds no
                    // more, or what was then committed again.
                    let took = log.iter().filter(|entry| took(entry));
                    commits.extend(
                        took.flat_map(Entry::brought)
                            .filter(|it| ever.ids.contains(it)),
                    );
                    if files.is_none() {
                        files = Some(self.objects(cwd, &tip, &public).await?);
                    }
                    let files = files.as_deref().unwrap_or_default();
                    let files: HashMap<_, _> = files.lines().filter_map(object).collect();
                    let theirs = self.objects(cwd, &commits, &public).await?;
                    let same = theirs.lines().filter_map(object);
                    let same = same.filter_map(|(id, _)| Some((id, *files.get(id)?)));
                    self.holds_unshown(cwd, same.collect(), &public).await?
                }
            };
            if is_private {
                let from = held.remote.filter(|name| remotes[name].takes_private());
                let from = from.map(str::to_owned);
                return Ok(Look::Private { repository, from });
            }
        }
        Ok(Look::Public(commit))
    }

    /// Why what is checked out may not go to a repository that is yet to be
    /// made and then added as `preferred`: said before it is made. The push
    /// itself is judged again.
    pub async fn publish_refusal(&self, cwd: &Path, preferred: &str) -> Option<String> {
        // Without these the publish fails by itself.
        let listing = self.asked(cwd, &["remote", "-v"]).await.ok()?;
        let branch = self.head_ref_branch(cwd).await.ok()??;
        let target = free_remote_name(&listing, preferred);
        let source = format!("refs/heads/{branch}");
        let looked = self.refuse_private_commits(cwd, &source, Some(&branch), Some(&target));
        match looked.await {
            Err(Error::Git(error)) if error.operation == REFUSAL => Some(error.detail),
            _ => None,
        }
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

    /// Whether one of these files and folders (with where they are) is nowhere in
    /// the public history. [`Self::objects`] leaves out only what the newest
    /// public commits have.
    async fn holds_unshown(
        &self,
        cwd: &Path,
        mut same: HashMap<&str, &str>,
        public: &BTreeSet<&str>,
    ) -> Result<bool> {
        if same.is_empty() || public.is_empty() {
            return Ok(!same.is_empty());
        }
        let public: String = public.iter().map(|commit| format!("{commit}\n")).collect();
        let whole = same.values().any(|path| path.is_empty());
        if whole {
            let args = ["log", "--format=%T", "--stdin"];
            let folders = Exec::new(OPERATION, cwd, args)
                .stdin(public.as_bytes())
                .max_output(MAX_OUTPUT);
            for id in self.stdout(folders).await?.lines() {
                same.remove(id);
            }
        }
        let paths: BTreeSet<&str> = same.values().copied().collect();
        if paths.is_empty() || paths.contains("") {
            return Ok(!same.is_empty());
        }
        let paths: String = paths
            .iter()
            .map(|path| format!(":(top,literal){path}\n"))
            .collect();
        let asked = format!("{public}--\n{paths}");
        let args = [
            "log",
            "--format=",
            "--raw",
            "-t",
            "--no-abbrev",
            "--no-renames",
            "--stdin",
        ];
        let changes = Exec::new(OPERATION, cwd, args)
            .stdin(asked.as_bytes())
            .max_output(MAX_OUTPUT);
        // `:100644 100644 <old> <new> M<tab>path`
        for line in self.stdout(changes).await?.lines() {
            for id in line.split(' ').skip(2).take(2) {
                same.remove(id);
            }
        }
        Ok(!same.is_empty())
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

/// The id and the place in a line of `rev-list --objects`, unless it is a
/// commit or empty. A commit's own folder has an empty place.
fn object(line: &str) -> Option<(&str, &str)> {
    line.split_once(' ').filter(|(id, _)| !EMPTY.contains(id))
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
        match remote_of(remotes, name) {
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
        ..refusal(REFUSAL, "git", cwd, detail)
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
    fn a_log_names_a_remote_only_in_gits_own_words() {
        for (said, named) in [
            ("branch: Created from acme/feature/8", true),
            ("branch: Reset to refs/remotes/acme/x", true),
            ("reset: moving to acme/x", true),
            ("merge refs/remotes/acme/x: Fast-forward", true),
            ("pull -q acme x: Fast-forward", true),
            ("fetch acme feature/8:mine: storing head", true),
            (
                "pull https://source.tanstack.com/acme/app.private x: Fast-forward",
                true,
            ),
            (
                "commit (merge): Merge remote-tracking branch 'acme/x' into mine",
                true,
            ),
            ("branch: Created from my-acme/x", false),
            ("branch: Created from acme", false),
            ("pull origin acme: Fast-forward", false),
            ("pull origin acme/x: Fast-forward", false),
            ("commit: the acme/ folder", false),
            ("commit: Bump @acme/ui, see acme/ui", false),
            ("rebase (pick): Merge acme/x", false),
        ] {
            let line = format!("a\0b c\0{said}");
            let entry = Entry::read(&line).unwrap();
            assert_eq!(
                entry.names("acme", Some("acme/app.private")),
                named,
                "{said}"
            );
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
            let full = format!("refs/remotes/{below}");
            assert_eq!(remote_of(&remotes, &full), remote, "{below}");
        }
    }
}
