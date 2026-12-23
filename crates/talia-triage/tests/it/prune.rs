//! Which old clones are deleted, and all that keeps one.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use talia_app::Want;
use talia_kernel::{FolderInUse, TerminalActivity};
use talia_model::ThreadId;
use talia_prims::Clock as _;
use talia_triage::Triage;

use crate::{Machine, git, input, variables};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// What the rest of the server says of a folder: why it stays.
#[derive(Default)]
struct Users {
    says: Mutex<Option<String>>,
    /// Run when the folder is asked about the second time: what arrives
    /// between the two looks at a clone.
    between: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    asked: Mutex<u32>,
}

#[async_trait]
impl FolderInUse for Users {
    async fn reason_to_keep(&self, _folder: &Path) -> Option<String> {
        let mut asked = self.asked.lock().unwrap();
        *asked += 1;
        if *asked == 2
            && let Some(arrives) = self.between.lock().unwrap().take()
        {
            arrives();
        }
        self.says.lock().unwrap().clone()
    }
}

/// The folders terminals are open in.
#[derive(Default)]
struct Terminals(Mutex<Vec<PathBuf>>);

#[async_trait]
impl TerminalActivity for Terminals {
    async fn has_active_subprocess(&self, _thread_id: &ThreadId) -> bool {
        false
    }

    async fn is_open_in(&self, folders: &[PathBuf]) -> bool {
        let open = self.0.lock().unwrap();
        folders.iter().any(|folder| open.contains(folder))
    }
}

/// A server that cloned the commit it was built from and is then updated.
struct Cache {
    machine: Machine,
    users: Arc<Users>,
    terminals: Arc<Terminals>,
    /// The clone of the first server.
    old: PathBuf,
}

impl Cache {
    async fn new() -> Self {
        let mut machine = Machine::new();
        // As from GitHub: the clones have no file they did not check out.
        let served = machine.folder.path().to_owned();
        for setting in ["uploadpack.allowFilter", "uploadpack.allowAnySHA1InWant"] {
            git(&served, &machine.repository, &["config", setting, "true"]);
        }
        let url = format!("file://{}", machine.repository.display());
        machine.repository = PathBuf::from(url);
        let old = machine.base().join("source").join(&machine.built);
        let cache = Self {
            machine,
            users: Arc::default(),
            terminals: Arc::default(),
            old,
        };
        cache.session(&cache.machine.built).await;
        assert!(cache.old.join("a").is_file());
        // A partial clone, as of the real repository.
        cache.inside("test \"$(git config remote.origin.partialclonefilter)\" = blob:none");
        cache
    }

    fn server(&self, commit: &str) -> Triage {
        let version = Some(format!("talia {commit}\n"));
        self.machine
            .server(version, &self.machine.repository)
            .in_use_by(
                Want::ready(self.users.clone()),
                Want::ready(self.terminals.clone()),
            )
    }

    /// A session on a server built from `commit`, and what it starts.
    async fn session(&self, commit: &str) {
        let server = self.server(commit);
        server.prepare(input()).await.unwrap();
        server.drain().await;
    }

    async fn days(&self, days: u32) {
        self.machine.clock.advance(DAY * days).await;
    }

    fn newest(&self) -> &str {
        &self.machine.newest[..12]
    }

    /// Much later, a session on the updated server.
    async fn updated(&self) {
        self.days(30).await;
        self.session(self.newest()).await;
    }

    /// Runs a script in the old clone.
    fn inside(&self, script: &str) {
        let output = Command::new("sh")
            .args(["-euc", script])
            .current_dir(&self.old)
            .env_clear()
            .envs(variables(self.machine.folder.path()))
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{script}: {said}");
    }

    fn packs(&self) -> usize {
        std::fs::read_dir(self.old.join(".git/objects/pack"))
            .unwrap()
            .count()
    }

    fn set_aside(&self) -> usize {
        std::fs::read_dir(self.machine.base().join("source-staging"))
            .unwrap()
            .count()
    }
}

#[tokio::test]
async fn an_old_clone_nobody_wants_goes() {
    let cache = Cache::new().await;
    // Looking changes nothing.
    cache.inside("git status; git log -1; git branch -a; git diff");
    cache.updated().await;
    assert!(!cache.old.exists());
    assert_eq!(cache.set_aside(), 0);
    let new = cache.machine.base().join("source").join(cache.newest());
    assert_eq!(std::fs::read_to_string(new.join("a")).unwrap(), "two");
}

#[tokio::test]
async fn a_clone_stays_two_weeks_after_the_last_session_that_was_sent_to_it() {
    let cache = Cache::new().await;
    cache.days(13).await;
    cache.session(cache.newest()).await;
    assert!(cache.old.exists());

    // A session is sent to it again: the two weeks start over.
    cache.days(30).await;
    cache.session(&cache.machine.built).await;
    assert!(cache.old.exists());
    cache.days(13).await;
    cache.session(cache.newest()).await;
    assert!(cache.old.exists());
    cache.days(1).await;
    cache.session(cache.newest()).await;
    assert!(!cache.old.exists());
}

#[tokio::test]
async fn the_clone_of_the_session_stays_even_when_its_use_cannot_be_noted() {
    let cache = Cache::new().await;
    cache.inside("chmod a-w .git/talia-triage");
    cache.days(30).await;
    cache.session(&cache.machine.built).await;
    assert!(cache.old.exists());
}

#[tokio::test]
async fn a_clone_with_anything_of_its_own_stays() {
    let cases = [
        // Changes.
        "echo more >> a",
        "echo new > new",
        "echo more >> a; git add a",
        "rm a",
        "git update-index --assume-unchanged a; echo more >> a",
        "git update-index --skip-worktree a; echo more >> a",
        "echo junk > junk; echo junk >> .git/info/exclude",
        // Commits that are nowhere else.
        "echo more >> a; git commit -qam mine",
        "git switch -qc mine; echo more >> a; git commit -qam mine; git checkout -q --detach HEAD~1",
        "echo more >> a; git commit -qam mine; git reset -q --hard HEAD~1",
        "c=$(git commit-tree -m mine -p HEAD 'HEAD^{tree}'); git tag mine $c",
        "git notes add -m mine",
        "echo more >> a; git stash -q",
        "git commit-tree -m mine -p HEAD 'HEAD^{tree}'",
        // Other objects that are nowhere else: what a tag of the commit that
        // is checked out says, a tagged file, a file that was staged once, and
        // a branch that origin has dropped since.
        "git tag -a mine -m 'long notes'",
        "git tag -a mine -m 'long notes'; git gc -q",
        "git tag mine $(echo notes | git hash-object -w --stdin)",
        "echo notes > new; git add new; git rm -qf new",
        "git switch -qc wip; echo more >> a; git commit -qam wip; git push -q origin wip
         git checkout -q --detach HEAD~1; git branch -qD wip
         git -C ../../../repository branch -qD wip",
        // Something is going on.
        "touch .git/index.lock",
        "git rev-parse HEAD > .git/MERGE_HEAD",
        "git worktree add -q --detach ../../elsewhere",
        // Not as it was made.
        "git remote add other ../../repository",
        "git config remote.origin.url /nowhere",
        "git config --add remote.origin.url /nowhere",
        "echo . > .git/commondir",
        "echo 'ref: refs/heads/gone' > .git/HEAD",
        "echo junk > .git/HEAD",
        // The marker.
        "rm .git/talia-triage",
        "echo junk > .git/talia-triage",
        "printf 'abcdef12 0\\n' > .git/talia-triage",
        "mv .git/talia-triage ../../marker; ln -s \"$PWD/../../marker\" .git/talia-triage",
        // `.git` is somewhere else.
        "mv .git ../../moved; ln -s \"$PWD/../../moved\" .git",
        "mv .git ../../moved; echo \"gitdir: $PWD/../../moved\" > .git",
    ];
    for case in cases {
        let cache = Cache::new().await;
        cache.inside(case);
        cache.updated().await;
        assert!(cache.old.is_dir(), "deleted after: {case}");
    }
}

#[tokio::test]
async fn what_arrives_between_the_two_looks_keeps_the_clone() {
    for marker in [false, true] {
        let cache = Cache::new().await;
        let arrives: Box<dyn FnOnce() + Send> = if marker {
            // Another server sends a session to the clone.
            let file = cache.old.join(".git/talia-triage");
            let line = std::fs::read_to_string(&file).unwrap();
            let commit = line.split_once(' ').unwrap().0.to_owned();
            let clock = Arc::clone(&cache.machine.clock);
            Box::new(move || {
                let line = format!("{commit} {}\n", clock.now_millis());
                std::fs::write(file, line).unwrap();
            })
        } else {
            let file = cache.old.join("new");
            Box::new(move || std::fs::write(file, "new").unwrap())
        };
        *cache.users.between.lock().unwrap() = Some(arrives);
        cache.updated().await;
        assert!(cache.old.is_dir(), "marker: {marker}");
        assert!(cache.users.between.lock().unwrap().is_none());
    }
}

#[tokio::test]
async fn asking_fetches_nothing_into_the_clone() {
    let cache = Cache::new().await;
    // `status` would look for a rename, in a file the clone never had.
    cache.inside("git reset -q --soft origin/main");
    let before = cache.packs();
    cache.updated().await;
    assert!(cache.old.exists());
    assert_eq!(cache.packs(), before);
}

#[tokio::test]
async fn a_branch_named_as_the_commit_hides_nothing() {
    let cache = Cache::new().await;
    cache.inside(&format!(
        "git switch -qc {}; echo more >> a; git commit -qam mine; git checkout -q --detach HEAD~1",
        cache.machine.built
    ));
    cache.updated().await;
    assert!(cache.old.exists());
}

#[tokio::test]
async fn only_folders_that_the_server_made_under_their_own_names_go() {
    let cache = Cache::new().await;
    let source = cache.machine.base().join("source");
    let built = cache.machine.built.clone();
    // A copy under another commit's name, a clone somebody made by hand, and
    // folders that are not named as commits, though git would take the name.
    cache.inside(
        "cp -a . ../1234abcd
         git clone -q ../../../repository ../deadbeef
         cp -a . ../main; echo 'main 0' > ../main/.git/talia-triage
         cp -a . ../DEADBEE1; echo 'DEADBEE1 0' > ../DEADBEE1/.git/talia-triage
         echo file > ../cafe0123",
    );
    // A link to a clone that would go if it were here.
    let elsewhere = cache.machine.base().join("elsewhere");
    let full = git(
        cache.machine.folder.path(),
        &cache.old,
        &["rev-parse", "HEAD"],
    );
    cache.inside(&format!(
        "cp -a . ../../elsewhere; echo '{full} 0' > ../../elsewhere/.git/talia-triage"
    ));
    std::os::unix::fs::symlink(&elsewhere, source.join(&full)).unwrap();

    cache.updated().await;
    assert!(!source.join(&built).exists());
    for stays in ["1234abcd", "deadbeef", "main", "DEADBEE1", "cafe0123"] {
        assert!(source.join(stays).exists(), "{stays}");
    }
    assert!(source.join(&full).is_symlink());
    assert!(elsewhere.join("a").is_file());
}

#[tokio::test]
async fn nothing_is_deleted_through_a_link_in_place_of_the_cache() {
    for folder in ["source", "source-staging"] {
        let cache = Cache::new().await;
        let here = cache.machine.base().join(folder);
        let there = cache.machine.folder.path().join("there");
        std::fs::rename(&here, &there).unwrap();
        std::os::unix::fs::symlink(&there, &here).unwrap();
        cache.updated().await;
        assert!(cache.old.join("a").is_file(), "{folder}");
    }
}

#[tokio::test]
async fn a_clone_that_somebody_uses_stays() {
    let cache = Cache::new().await;
    *cache.users.says.lock().unwrap() = Some("a thread uses it".to_owned());
    cache.updated().await;
    assert!(cache.old.exists());
    *cache.users.says.lock().unwrap() = None;

    // By its name or by where it really is.
    for folder in [cache.old.clone(), cache.old.canonicalize().unwrap()] {
        *cache.terminals.0.lock().unwrap() = vec![folder];
        cache.updated().await;
        assert!(cache.old.exists());
    }
    cache.terminals.0.lock().unwrap().clear();

    cache.updated().await;
    assert!(!cache.old.exists());
}

#[tokio::test]
async fn without_somebody_to_ask_nothing_is_deleted() {
    let cache = Cache::new().await;
    cache.days(30).await;
    let version = || Some(format!("talia {}\n", cache.newest()));
    let server = || cache.machine.server(version(), &cache.machine.repository);
    let users = || Want::ready(cache.users.clone() as Arc<dyn FolderInUse>);
    let terminals = || Want::ready(cache.terminals.clone() as Arc<dyn TerminalActivity>);
    for server in [
        server(),
        server().in_use_by(Want::absent(), terminals()),
        server().in_use_by(users(), Want::absent()),
    ] {
        server.prepare(input()).await.unwrap();
        server.drain().await;
        assert!(cache.old.exists());
    }
}

#[tokio::test]
async fn nothing_is_pruned_while_the_source_cannot_be_had() {
    let cache = Cache::new().await;
    cache.days(30).await;
    let server = cache
        .machine
        .server(None, &cache.machine.folder.path().join("nowhere"))
        .in_use_by(
            Want::ready(cache.users.clone()),
            Want::ready(cache.terminals.clone()),
        );
    server.prepare(input()).await.unwrap();
    server.drain().await;
    assert!(cache.old.exists());
}
