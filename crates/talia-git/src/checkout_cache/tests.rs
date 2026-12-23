//! Upstream's `worktreeCheckoutCache.test.ts`, case by case under its names,
//! and what talia promises on top. macOS clones for real; elsewhere `cp -a`
//! stands in, which keeps modification times as a clone does.

use std::fs;
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use talia_prims::{ManualClock, UuidSource};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

use super::{CheckoutCache, CheckoutCloner, native_cloner};
use crate::{Env, GitDriver, GitSettings, NewWorktree, Result, WorktreeSettings};

mod upstream;

#[derive(Debug, Default)]
struct Ids(AtomicU64);

impl UuidSource for Ids {
    fn v4(&self) -> String {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        self.0.fetch_add(1, Ordering::Relaxed);
        // The shape of a UUID, which is all that some of them are read by.
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        format!("{:08x}-0000-4000-8000-{next:012x}", std::process::id())
    }

    fn v7(&self) -> String {
        self.v4()
    }
}

#[derive(Debug)]
struct Copying;

impl CheckoutCloner for Copying {
    fn clone_path(&self, source: &Path, destination: &Path) -> io::Result<()> {
        if fs::symlink_metadata(destination).is_ok() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let status = Command::new("cp")
            .arg("-a")
            .args([source, destination])
            .status()?;
        status
            .success()
            .then_some(())
            .ok_or_else(|| io::Error::other("cp failed"))
    }
}

fn cloner() -> Arc<dyn CheckoutCloner> {
    native_cloner().unwrap_or_else(|| Arc::new(Copying))
}

type Then = Box<dyn Fn(&Path) -> io::Result<()> + Send + Sync>;

/// Clones `after` paths, then does something in place of the next.
struct Interrupted {
    after: usize,
    done: AtomicUsize,
    then: Then,
}

impl std::fmt::Debug for Interrupted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Interrupted")
    }
}

impl CheckoutCloner for Interrupted {
    fn clone_path(&self, source: &Path, destination: &Path) -> io::Result<()> {
        if self.done.fetch_add(1, Ordering::SeqCst) == self.after {
            (self.then)(destination)?;
        }
        cloner().clone_path(source, destination)
    }
}

fn interrupted(
    after: usize,
    then: impl Fn(&Path) -> io::Result<()> + Send + Sync + 'static,
) -> Arc<dyn CheckoutCloner> {
    Arc::new(Interrupted {
        after,
        done: AtomicUsize::new(0),
        then: Box::new(then),
    })
}

struct Fixture {
    _temp: TempDir,
    root: PathBuf,
    repo: PathBuf,
    env: Env,
    driver: GitDriver,
    cache_dir: PathBuf,
    clock: Arc<ManualClock>,
    cache: CheckoutCache,
}

fn now() -> i64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    i64::try_from(since.unwrap().as_millis()).unwrap()
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let home = root.join("home");
        fs::create_dir_all(&home).unwrap();
        let mut env = Env::new();
        for (key, value) in [
            ("PATH", std::env::var("PATH").unwrap()),
            ("HOME", home.to_string_lossy().into_owned()),
            (
                "XDG_CONFIG_HOME",
                home.join(".config").to_string_lossy().into_owned(),
            ),
            ("GIT_CONFIG_NOSYSTEM", "1".to_owned()),
            ("GIT_CONFIG_GLOBAL", "/dev/null".to_owned()),
            (
                "GIT_TRACE2_EVENT",
                root.join("trace").to_string_lossy().into_owned(),
            ),
        ] {
            env.insert(key.into(), value.into());
        }
        let driver = GitDriver::new(GitSettings::new(env.clone()), Arc::new(Ids::default()));
        let repo = root.join("repo");
        fs::create_dir(&repo).unwrap();
        let cache_dir = root.join("caches").join("worktree-checkouts");
        let clock = Arc::new(ManualClock::at(now()));
        let cache = cache_at(&cache_dir, &home, cloner(), clock.clone());
        let fixture = Self {
            _temp: temp,
            root,
            repo,
            env,
            driver,
            cache_dir,
            clock,
            cache,
        };
        fixture.git(&["init", "-q", "-b", "main"]);
        fixture.git(&["config", "user.name", "Test"]);
        fixture.git(&["config", "user.email", "test@test.com"]);
        fixture.git(&["config", "filter.probe.smudge", "cat"]);
        fixture.git(&["config", "filter.probe.clean", "cat"]);
        fixture.write(
            ".gitattributes",
            "*.bat text eol=crlf\n*.gen filter=probe\n",
        );
        fixture.write("README.md", "# test\n");
        fixture.write("run.bat", "echo hi\r\n");
        fixture.write("src/tool.sh", "#!/bin/sh\n");
        fs::set_permissions(
            fixture.repo.join("src/tool.sh"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        symlink("README.md", fixture.repo.join("readme-link")).unwrap();
        fixture.commit("initial");
        fixture
    }

    fn with_cloner(&mut self, cloner: Arc<dyn CheckoutCloner>) {
        self.cache = cache_at(
            &self.cache_dir,
            &self.root.join("home"),
            cloner,
            self.clock.clone(),
        );
    }

    fn git_in(&self, cwd: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .env_clear()
            .envs(&self.env)
            .env_remove("GIT_TRACE2_EVENT")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8(output.stdout).unwrap();
        text.strip_suffix('\n').unwrap_or(&text).to_owned()
    }

    fn git(&self, args: &[&str]) -> String {
        self.git_in(&self.repo, args)
    }

    fn write(&self, name: &str, contents: &str) {
        let path = self.repo.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn commit(&self, message: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", message]);
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn request(&self, name: &str) -> NewWorktree {
        NewWorktree {
            cwd: self.repo.clone(),
            ref_name: "main".into(),
            new_ref_name: Some(name.into()),
            base_ref_name: None,
            path: Some(self.path(name).to_string_lossy().into_owned()),
        }
    }

    fn settings(&self, fast: bool) -> WorktreeSettings {
        WorktreeSettings {
            default_directory: self.root.join("worktrees"),
            home: self.root.join("home"),
            checkout_cache: fast.then(|| self.cache.clone()),
            ..WorktreeSettings::default()
        }
    }

    async fn create_with(&self, request: &NewWorktree, fast: bool) -> Result<PathBuf> {
        // Without the background build, which the tests ask for themselves.
        let settings = self.settings(fast);
        let created = self
            .driver
            .create_worktree(request, &settings, None)
            .await?;
        self.settled().await;
        Ok(PathBuf::from(created.path))
    }

    async fn create(&self, name: &str) -> PathBuf {
        self.create_with(&self.request(name), true).await.unwrap()
    }

    /// git's ordinary checkout.
    async fn stock(&self, name: &str) -> PathBuf {
        self.create_with(&self.request(name), false).await.unwrap()
    }

    /// Waits until no background build is left.
    async fn settled(&self) {
        loop {
            let pending = self.cache.inner.pending.lock().unwrap().len();
            if pending == 0 {
                return;
            }
            tokio::task::yield_now().await;
        }
    }

    async fn build(&self, worktree: &Path) {
        self.cache
            .build(&self.driver, worktree, self.cache.generation(), "0")
            .await
            .unwrap();
    }

    /// The command lines git was started with since the last call.
    fn commands(&self) -> Vec<Vec<String>> {
        let trace = fs::read_to_string(self.root.join("trace")).unwrap_or_default();
        let _ = fs::remove_file(self.root.join("trace"));
        trace
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|event| event["event"] == "start")
            .map(|event| {
                let argv = event["argv"].as_array().unwrap();
                argv.iter()
                    .map(|a| a.as_str().unwrap_or_default().to_owned())
                    .collect()
            })
            .collect()
    }

    /// Creates `name` and says whether git checked it out itself.
    async fn create_and_see(&self, name: &str) -> (PathBuf, bool) {
        self.commands();
        let created = self.create(name).await;
        let folder = self.path(name).to_string_lossy().into_owned();
        let with_git = self.commands().iter().any(|argv| {
            let has = |wanted: &str| argv.iter().any(|a| a == wanted);
            has("worktree") && has("add") && has(&folder) && !has("--no-checkout")
        });
        (created, with_git)
    }

    /// The only entry's files.
    fn cached_files(&self) -> PathBuf {
        let bucket = only(&self.cache_dir);
        only(&bucket).join("files")
    }

    /// The cached checkouts of all repositories.
    fn cached(&self) -> Vec<String> {
        let Ok(buckets) = fs::read_dir(&self.cache_dir) else {
            return Vec::new();
        };
        buckets
            .flat_map(|bucket| fs::read_dir(bucket.unwrap().path()).unwrap())
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect()
    }

    /// Every tracked file with its mode and contents.
    fn snapshot(&self, worktree: &Path) -> Vec<(String, u32, Vec<u8>)> {
        self.git_in(worktree, &["ls-files", "-z"])
            .split('\0')
            .filter(|name| !name.is_empty())
            .map(|name| {
                let file = worktree.join(name);
                let metadata = fs::symlink_metadata(&file).unwrap();
                let contents = if metadata.is_symlink() {
                    fs::read_link(&file)
                        .unwrap()
                        .into_os_string()
                        .into_encoded_bytes()
                } else {
                    fs::read(&file).unwrap()
                };
                (name.to_owned(), metadata.mode(), contents)
            })
            .collect()
    }

    /// git's recorded stat data matches each file, so status reads none.
    fn index_matches_files(&self, worktree: &Path) -> bool {
        let debug = self.git_in(worktree, &["ls-files", "--debug"]);
        let mut name = "";
        let mut matched = 0;
        for line in debug.lines() {
            if !line.starts_with(' ') {
                name = line;
                continue;
            }
            let stat = fs::symlink_metadata(worktree.join(name)).unwrap();
            let number = |label: &str| {
                let rest = line.split(label).nth(1)?;
                rest.split_whitespace().next()?.parse::<u64>().ok()
            };
            if let Some(ino) = number("ino: ") {
                if ino != stat.ino() & 0xffff_ffff {
                    return false;
                }
                matched += 1;
            }
            if number("size: ").is_some_and(|size| size != stat.size()) {
                return false;
            }
        }
        matched > 0
    }

    /// The same checkout as git's own, as far as anybody can see.
    fn assert_as_stock(&self, worktree: &Path, stock: &Path) {
        assert_eq!(self.snapshot(worktree), self.snapshot(stock));
        assert_eq!(self.git_in(worktree, &["status", "--porcelain"]), "");
        assert_eq!(
            self.git_in(worktree, &["ls-files", "-s"]),
            self.git_in(stock, &["ls-files", "-s"])
        );
        assert!(!self.record(worktree).join("locked").exists());
        // Again with every file read: new times leave git nothing to trust.
        for (name, _, _) in self.snapshot(worktree) {
            super::disk::touch(&worktree.join(name), 1_000);
        }
        assert_eq!(self.git_in(worktree, &["status", "--porcelain"]), "");
    }

    fn record(&self, worktree: &Path) -> PathBuf {
        let link = fs::read_to_string(worktree.join(".git")).unwrap();
        PathBuf::from(link.strip_prefix("gitdir: ").unwrap().trim_end())
    }
}

fn cache_at(
    cache_dir: &Path,
    home: &Path,
    cloner: Arc<dyn CheckoutCloner>,
    clock: Arc<ManualClock>,
) -> CheckoutCache {
    CheckoutCache::new(
        cache_dir.to_owned(),
        cloner,
        home.to_owned(),
        Some(home.join(".config")),
        Arc::new(Ids::default()),
        clock,
    )
}

fn only(folder: &Path) -> PathBuf {
    let mut entries: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(entries.len(), 1, "{entries:?}");
    entries.remove(0)
}

/// The worktree was taken back without being unlocked first: killed between
/// the two, what was left would read as whole.
fn removed_with_its_lock_on(commands: &[Vec<String>]) {
    let has = |argv: &Vec<String>, wanted: &str| argv.iter().any(|a| a == wanted);
    assert!(
        !commands.iter().any(|argv| has(argv, "unlock")),
        "{commands:?}"
    );
    assert!(commands.iter().any(|argv| {
        has(argv, "remove") && argv.iter().filter(|a| *a == "--force").count() == 2
    }));
}

fn hook(fixture: &Fixture, name: &str, script: &str) {
    let hook = fixture.repo.join(".git/hooks").join(name);
    fs::write(&hook, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A repository with one cached checkout of its first commit.
async fn cached() -> Fixture {
    let fixture = Fixture::new();
    let base = fixture.stock("base").await;
    fixture.build(&base).await;
    assert_eq!(fixture.cached().len(), 1);
    fixture
}

#[tokio::test]
async fn clones_a_cached_checkout_that_matches_what_git_worktree_add_writes() {
    let fixture = cached().await;
    let base = fixture.path("base");
    let (fast, with_git) = fixture.create_and_see("fast").await;
    assert!(!with_git);
    fixture.assert_as_stock(&fast, &base);
    assert_eq!(
        fixture.git_in(&fast, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "fast"
    );
    assert!(fixture.index_matches_files(&fast));
    fixture.git_in(&fast, &["fsck", "--connectivity-only"]);
    // The clone has its own files: editing one leaves the cache and the other
    // worktree alone.
    fs::write(fast.join("README.md"), "changed\n").unwrap();
    assert_eq!(fixture.git_in(&base, &["status", "--porcelain"]), "");
    assert_eq!(
        fs::read_to_string(fixture.cached_files().join("README.md")).unwrap(),
        "# test\n"
    );
}

#[tokio::test]
async fn moves_an_older_cached_checkout_to_the_requested_commit() {
    let fixture = cached().await;
    fixture.write("README.md", "# newer\n");
    fixture.write("added.txt", "new file\n");
    fs::remove_file(fixture.repo.join("run.bat")).unwrap();
    fixture.commit("newer");
    let (fast, with_git) = fixture.create_and_see("fast").await;
    assert!(!with_git);
    let stock = fixture.stock("stock").await;
    fixture.assert_as_stock(&fast, &stock);
}

#[tokio::test]
async fn caches_a_far_newer_commit_by_moving_the_older_cached_checkout() {
    let fixture = cached().await;
    for index in 0..600 {
        fixture.write(&format!("many/{index}.txt"), &format!("{index}\n"));
    }
    fixture.write("README.md", "# newer\n");
    fixture.commit("many files");
    let stock = fixture.stock("stock").await;
    fixture.build(&stock).await;
    assert_eq!(fixture.cached().len(), 2);
    let (fast, with_git) = fixture.create_and_see("fast").await;
    assert!(!with_git);
    fixture.assert_as_stock(&fast, &stock);
    assert!(fixture.index_matches_files(&fast));
}

#[tokio::test]
async fn moves_the_cached_checkout_when_the_list_of_changes_is_larger_than_1_mb() {
    let fixture = cached().await;
    let folder = "f".repeat(200);
    for index in 0..6000 {
        fixture.write(&format!("{folder}/{index}.txt"), "x\n");
    }
    fixture.commit("many long paths");
    let (fast, with_git) = fixture.create_and_see("fast").await;
    assert!(!with_git);
    let stock = fixture.stock("stock").await;
    fixture.assert_as_stock(&fast, &stock);
}

#[tokio::test]
async fn runs_the_post_checkout_hook_as_git_worktree_add_would() {
    let fixture = cached().await;
    let marker = fixture.path("hook-args");
    let hook = fixture.repo.join(".git/hooks/post-checkout");
    fs::write(
        &hook,
        format!("#!/bin/sh\necho \"$@\" > \"{}\"\n", marker.display()),
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    let (_, with_git) = fixture.create_and_see("fast").await;
    assert!(!with_git);
    let commit = fixture.git(&["rev-parse", "main"]);
    assert_eq!(
        fs::read_to_string(marker).unwrap().trim(),
        format!("{} {commit} 1", "0".repeat(40))
    );
}

#[tokio::test]
async fn does_not_cache_checkouts_whose_attributes_name_a_filter() {
    let fixture = Fixture::new();
    fixture.write(".gitattributes", "*.bin filter=lfs\n");
    fixture.write("asset.bin", "pointer\n");
    fixture.commit("lfs");
    let stock = fixture.stock("stock").await;
    fixture.build(&stock).await;
    let (_, with_git) = fixture.create_and_see("next").await;
    assert!(with_git);
}

/// Upstream's table "checks out with Git when $name".
async fn checks_out_with_git_when(change: impl FnOnce(&Fixture)) {
    let fixture = cached().await;
    change(&fixture);
    let (created, with_git) = fixture.create_and_see("fallback").await;
    assert!(with_git);
    let stock = fixture.stock("stock").await;
    fixture.assert_as_stock(&created, &stock);
}

#[tokio::test]
async fn checks_out_with_git_when_a_cached_file_changed() {
    checks_out_with_git_when(|fixture| {
        fs::write(fixture.cached_files().join("README.md"), "tampered with\n").unwrap();
    })
    .await;
}

#[tokio::test]
async fn checks_out_with_git_when_a_file_was_added_to_the_cache() {
    checks_out_with_git_when(|fixture| {
        fs::write(fixture.cached_files().join("src/extra.txt"), "extra\n").unwrap();
    })
    .await;
}

#[tokio::test]
async fn checks_out_with_git_when_the_repository_s_checkout_settings_changed() {
    checks_out_with_git_when(|fixture| {
        fixture.git(&["config", "core.autocrlf", "true"]);
    })
    .await;
}

#[tokio::test]
async fn checks_out_with_git_when_attributes_changed_since_the_cached_commit() {
    // Moving the cached checkout forward would keep README.md's old line
    // endings.
    checks_out_with_git_when(|fixture| {
        fixture.write(
            ".gitattributes",
            "*.bat text eol=crlf\n*.gen filter=probe\n*.md text eol=crlf\n",
        );
        fixture.commit("crlf markdown");
    })
    .await;
}

#[tokio::test]
async fn checks_out_with_git_when_the_move_adds_a_file_that_uses_a_filter() {
    // The cached tree has the rule but no matching file; the move would run
    // the filter itself.
    checks_out_with_git_when(|fixture| {
        fixture.write("asset.gen", "generated\n");
        fixture.commit("generated asset");
    })
    .await;
}

#[tokio::test]
async fn a_changed_cache_entry_is_discarded_and_never_handed_out() {
    let fixture = cached().await;
    fs::write(fixture.cached_files().join("README.md"), "tampered with\n").unwrap();
    let settings = fixture.settings(true);
    let worktree = fixture.path("fast");
    let creation = super::Creation {
        cwd: &fixture.repo,
        worktree: &worktree,
        ref_name: "main",
        workers: "0",
        lock_reason: None,
    };
    fixture.git(&["checkout", "-q", "--detach"]);
    let cache = settings.checkout_cache.unwrap();
    assert!(!cache.create(&fixture.driver, creation).await.unwrap());
    assert!(!worktree.exists());
    assert_eq!(fixture.cached(), Vec::<String>::new());
    assert!(!fixture.git(&["worktree", "list"]).contains("fast"));
}

#[tokio::test]
async fn a_clone_that_fails_half_way_falls_back_and_keeps_what_was_there() {
    let mut fixture = cached().await;
    let seen = Arc::new(Mutex::new(None));
    let looked = Arc::clone(&seen);
    fixture.with_cloner(interrupted(2, move |destination| {
        let worktree = destination.parent().unwrap();
        let link = fs::read_to_string(worktree.join(".git"))?;
        let record = PathBuf::from(link.strip_prefix("gitdir: ").unwrap().trim_end());
        *looked.lock().unwrap() = Some((
            record.join("index").exists(),
            record.join("locked").exists(),
        ));
        Err(io::Error::other("the disk is full"))
    }));
    fixture.git(&["branch", "kept"]);
    let request = NewWorktree {
        ref_name: "kept".into(),
        new_ref_name: None,
        ..fixture.request("fast")
    };
    fixture.commands();
    let created = fixture.create_with(&request, true).await.unwrap();
    // Half filled, it was locked and had no index.
    assert_eq!(*seen.lock().unwrap(), Some((false, true)));
    let folder = created.to_string_lossy().into_owned();
    let commands = fixture.commands();
    removed_with_its_lock_on(&commands);
    assert!(commands.iter().any(|argv| {
        argv.contains(&"add".to_owned())
            && argv.contains(&folder)
            && !argv.contains(&"--no-checkout".to_owned())
    }));
    let stock = fixture.stock("stock").await;
    fixture.assert_as_stock(&created, &stock);
    assert_eq!(
        fixture.git(&["rev-parse", "kept"]),
        fixture.git(&["rev-parse", "main"])
    );
}

#[tokio::test]
async fn a_folder_that_was_there_before_is_left_to_git() {
    let fixture = cached().await;
    let worktree = fixture.path("fast");
    fs::create_dir(&worktree).unwrap();
    fs::write(worktree.join("mine"), "mine\n").unwrap();
    let made = fixture.create_with(&fixture.request("fast"), true).await;
    assert!(made.is_err());
    assert_eq!(fs::read_to_string(worktree.join("mine")).unwrap(), "mine\n");
}

/// What a server that is killed during a clone leaves: the task is dropped
/// with the clone half made, and nothing is taken back.
#[tokio::test]
async fn a_clone_cut_off_by_a_kill_reads_as_half_made() {
    let mut fixture = cached().await;
    let (reached, halfway): (Sender<()>, Receiver<()>) = channel();
    let (release, hold): (Sender<()>, Receiver<()>) = channel();
    let (reached, hold) = (Mutex::new(reached), Mutex::new(hold));
    fixture.with_cloner(interrupted(2, move |_| {
        reached.lock().unwrap().send(()).unwrap();
        let _ = hold.lock().unwrap().recv();
        Err(io::Error::other("killed"))
    }));
    let (driver, request, settings) = (
        fixture.driver.clone(),
        fixture.request("fast"),
        fixture.settings(true),
    );
    let creating = tokio::spawn(async move {
        driver
            .create_worktree(&request, &settings, None)
            .await
            .map(drop)
    });
    tokio::task::spawn_blocking(move || halfway.recv().unwrap())
        .await
        .unwrap();
    creating.abort();
    assert!(creating.await.unwrap_err().is_cancelled());
    release.send(()).unwrap();

    let worktree = fixture.path("fast");
    let record = fixture.record(&worktree);
    assert!(!record.join("index").exists());
    let reason = fs::read_to_string(record.join("locked")).unwrap();
    assert!(reason.starts_with("t3-create-"), "{reason}");
    assert_ne!(fixture.git_in(&worktree, &["status", "--porcelain"]), "");
}

#[tokio::test]
async fn a_cancelled_creation_leaves_neither_folder_nor_branch() {
    let mut fixture = cached().await;
    let cancel = CancellationToken::new();
    let fire = cancel.clone();
    fixture.with_cloner(interrupted(1, move |_| {
        fire.cancel();
        Ok(())
    }));
    let driver = fixture.driver.with_cancel(cancel);
    let settings = fixture.settings(true);
    let made = driver
        .create_worktree(&fixture.request("fast"), &settings, None)
        .await;
    assert!(made.unwrap_err().is_cancelled());
    assert!(!fixture.path("fast").exists());
    assert_eq!(fixture.git(&["branch", "--list", "fast"]), "");
    assert_eq!(fixture.cached().len(), 1);
}

#[tokio::test]
async fn a_cache_cleared_while_a_build_runs_gets_nothing_from_it() {
    let mut fixture = cached().await;
    for index in 0..600 {
        fixture.write(&format!("many/{index}.txt"), "x\n");
    }
    fixture.commit("many files");
    let newer = fixture.stock("newer").await;
    let (reached, halfway): (Sender<()>, Receiver<()>) = channel();
    let (release, hold): (Sender<()>, Receiver<()>) = channel();
    let (reached, hold) = (Mutex::new(reached), Mutex::new(hold));
    fixture.with_cloner(interrupted(0, move |_| {
        reached.lock().unwrap().send(()).unwrap();
        let _ = hold.lock().unwrap().recv();
        Ok(())
    }));
    let generation = fixture.cache.generation();
    let building = fixture
        .cache
        .schedule(&fixture.driver, &newer, generation, "0")
        .unwrap();
    tokio::task::spawn_blocking(move || halfway.recv().unwrap())
        .await
        .unwrap();
    let clearing = fixture.cache.clear().unwrap();
    release.send(()).unwrap();
    building.await.unwrap();
    clearing.await.unwrap();
    assert!(!fixture.cache_dir.exists());
    // Nor does one that was asked for before the clear.
    fixture
        .cache
        .build(&fixture.driver, &newer, generation, "0")
        .await
        .unwrap_err();
    assert_eq!(fixture.cached(), Vec::<String>::new());
}

#[tokio::test]
async fn keeps_three_checkouts_and_drops_repositories_unused_for_a_month() {
    let fixture = cached().await;
    let bucket = only(&fixture.cache_dir);
    let unused = fixture.cache_dir.join("0123456789abcdef");
    let someone_s = fixture.cache_dir.join("not-a-repository");
    fs::create_dir(&unused).unwrap();
    fs::create_dir(&someone_s).unwrap();
    fixture
        .clock
        .advance(std::time::Duration::from_secs(31 * 24 * 3600))
        .await;
    for round in 0..4 {
        // Changed attributes keep a cached checkout from being moved forward.
        fixture.write(".gitattributes", &format!("*.x{round} text\n"));
        fixture.commit("attributes");
        let stock = fixture.stock(&format!("round-{round}")).await;
        fixture.build(&stock).await;
    }
    assert_eq!(fs::read_dir(&bucket).unwrap().count(), 3);
    assert!(!unused.exists());
    assert!(someone_s.exists());
}

#[tokio::test]
async fn without_the_setting_git_is_asked_what_it_was_asked_before() {
    let fixture = cached().await;
    fixture.commands();
    fixture.stock("stock").await;
    let commands = fixture.commands();
    // `worktree add -h` only asks what git can do.
    let adds =
        |argv: &&Vec<String>| argv.iter().any(|a| a == "add") && !argv.iter().any(|a| a == "-h");
    assert_eq!(commands.iter().filter(adds).count(), 1);
    for argv in &commands {
        for never in [
            "--no-checkout",
            "hooks/post-index-change",
            "GIT_ATTR_SYSTEM",
            "diff-tree",
            "read-tree",
        ] {
            assert!(!argv.iter().any(|a| a == never), "{argv:?}");
        }
    }
    assert_eq!(native_cloner().is_some(), cfg!(target_os = "macos"));
}

/// The same for a creation that never used the cache.
#[tokio::test]
async fn a_cancelled_checkout_is_removed_with_its_lock_on() {
    let fixture = Fixture::new();
    let reached = fixture.path("reached");
    hook(
        &fixture,
        "post-checkout",
        &format!(": > '{}'; while :; do sleep 1; done", reached.display()),
    );
    let cancel = CancellationToken::new();
    let driver = fixture.driver.with_cancel(cancel.clone());
    let (request, settings) = (fixture.request("fast"), fixture.settings(false));
    fixture.commands();
    let made = tokio::join!(driver.create_worktree(&request, &settings, None), async {
        while !reached.exists() {
            tokio::task::yield_now().await;
        }
        cancel.cancel();
    })
    .0;
    assert!(made.unwrap_err().is_cancelled());
    assert!(!fixture.path("fast").exists());
    assert_eq!(fixture.git(&["branch", "--list", "fast"]), "");
    removed_with_its_lock_on(&fixture.commands());
}

/// The same, with the files cloned from the cache: the hook runs when the
/// index is in place.
#[tokio::test]
async fn a_clone_cancelled_during_its_hook_is_removed_with_its_lock_on() {
    let fixture = cached().await;
    let reached = fixture.path("reached");
    hook(
        &fixture,
        "post-checkout",
        &format!(": > '{}'; while :; do sleep 1; done", reached.display()),
    );
    let cancel = CancellationToken::new();
    let driver = fixture.driver.with_cancel(cancel.clone());
    let (request, settings) = (fixture.request("fast"), fixture.settings(true));
    fixture.commands();
    let made = tokio::join!(driver.create_worktree(&request, &settings, None), async {
        while !reached.exists() {
            tokio::task::yield_now().await;
        }
        cancel.cancel();
    })
    .0;
    assert!(made.unwrap_err().is_cancelled());
    assert!(!fixture.path("fast").exists());
    assert_eq!(fixture.git(&["branch", "--list", "fast"]), "");
    removed_with_its_lock_on(&fixture.commands());
}

#[tokio::test]
async fn a_clone_cancelled_right_after_the_registration_leaves_nothing() {
    let mut fixture = cached().await;
    let cancel = CancellationToken::new();
    let fire = cancel.clone();
    fixture.with_cloner(interrupted(0, move |_| {
        fire.cancel();
        Ok(())
    }));
    let driver = fixture.driver.with_cancel(cancel);
    let settings = fixture.settings(true);
    fixture.commands();
    let made = driver
        .create_worktree(&fixture.request("fast"), &settings, None)
        .await;
    assert!(made.unwrap_err().is_cancelled());
    assert!(!fixture.path("fast").exists());
    assert!(!fixture.git(&["worktree", "list"]).contains("/fast "));
    removed_with_its_lock_on(&fixture.commands());
}

/// Killed once the index is in place, the tree is whole and reads so.
#[tokio::test]
async fn a_server_killed_during_the_hook_leaves_a_whole_worktree() {
    let fixture = cached().await;
    let reached = fixture.path("reached");
    hook(
        &fixture,
        "post-checkout",
        &format!(": > '{}'", reached.display()),
    );
    let (driver, request, settings) = (
        fixture.driver.clone(),
        fixture.request("fast"),
        fixture.settings(true),
    );
    let creating = tokio::spawn(async move {
        driver
            .create_worktree(&request, &settings, None)
            .await
            .map(drop)
    });
    while !reached.exists() {
        tokio::task::yield_now().await;
    }
    creating.abort();
    let _ = creating.await;
    let worktree = fixture.path("fast");
    assert!(fixture.record(&worktree).join("index").exists());
    assert_eq!(fixture.git_in(&worktree, &["status", "--porcelain"]), "");
}

#[tokio::test]
async fn a_hook_that_prints_without_bound_fails_no_creation() {
    let fixture = cached().await;
    hook(
        &fixture,
        "post-checkout",
        "head -c 3000000 /dev/zero | tr '\\0' x; head -c 3000000 /dev/zero | tr '\\0' x >&2",
    );
    let (created, with_git) = fixture.create_and_see("fast").await;
    assert!(!with_git);
    assert_eq!(fixture.git_in(&created, &["status", "--porcelain"]), "");
}

#[tokio::test]
async fn checks_out_with_git_when_a_file_was_removed_from_the_cache() {
    checks_out_with_git_when(|fixture| {
        fs::remove_file(fixture.cached_files().join("src/tool.sh")).unwrap();
    })
    .await;
}

#[tokio::test]
async fn checks_out_with_git_when_a_hook_watches_the_index() {
    checks_out_with_git_when(|fixture| hook(fixture, "post-index-change", ":")).await;
}

#[tokio::test]
async fn checks_out_with_git_when_an_object_stands_for_another() {
    let fixture = cached().await;
    fixture.write("other", "# replaced\n");
    let other = fixture.git(&["hash-object", "-w", "other"]);
    fs::remove_file(fixture.repo.join("other")).unwrap();
    let readme = fixture.git(&["rev-parse", "HEAD:README.md"]);
    fixture.git(&["replace", &readme, &other]);
    let (created, with_git) = fixture.create_and_see("fallback").await;
    assert!(with_git);
    // git's own checkout writes the stand-in, and may call that a change.
    let stock = fixture.stock("stock").await;
    assert_eq!(fixture.snapshot(&created), fixture.snapshot(&stock));
    assert_eq!(
        fs::read_to_string(created.join("README.md")).unwrap(),
        "# replaced\n"
    );
}

#[tokio::test]
async fn checks_out_with_git_when_attributes_come_from_a_tree() {
    checks_out_with_git_when(|fixture| {
        fixture.git(&["config", "attr.tree", "HEAD"]);
    })
    .await;
}

#[tokio::test]
async fn checks_out_with_git_when_a_sparse_checkout_is_set() {
    checks_out_with_git_when(|fixture| {
        fixture.git(&["config", "core.sparseCheckout", "true"]);
    })
    .await;
}

#[tokio::test]
async fn keeps_nothing_of_a_repository_that_names_its_objects_by_sha256() {
    let fixture = Fixture::new();
    fs::remove_dir_all(fixture.repo.join(".git")).unwrap();
    fixture.git(&["init", "-q", "-b", "main", "--object-format=sha256"]);
    fixture.git(&["config", "user.name", "Test"]);
    fixture.git(&["config", "user.email", "test@test.com"]);
    fixture.git(&["config", "filter.probe.smudge", "cat"]);
    fixture.commit("initial");
    let stock = fixture.stock("stock").await;
    fixture.build(&stock).await;
    assert_eq!(fixture.cached(), Vec::<String>::new());
    let (created, with_git) = fixture.create_and_see("fast").await;
    assert!(with_git);
    fixture.assert_as_stock(&created, &stock);
}

/// A submodule that is not filled is an empty folder, as git leaves it.
#[tokio::test]
async fn clones_a_checkout_with_a_submodule() {
    let fixture = Fixture::new();
    let commit = fixture.git(&["rev-parse", "HEAD"]);
    let entry = format!("160000,{commit},vendor/lib");
    fixture.git(&["update-index", "--add", "--cacheinfo", &entry]);
    fixture.git(&["commit", "-qm", "submodule"]);
    let stock = fixture.stock("stock").await;
    fixture.build(&stock).await;
    let (fast, with_git) = fixture.create_and_see("fast").await;
    assert!(!with_git);
    assert_eq!(fixture.git_in(&fast, &["status", "--porcelain"]), "");
    assert_eq!(fs::read_dir(fast.join("vendor/lib")).unwrap().count(), 0);
    assert_eq!(
        fixture.git_in(&fast, &["ls-files", "-s"]),
        fixture.git_in(&stock, &["ls-files", "-s"])
    );
}

/// On a volume that ignores case or normalization the two would be one file.
#[tokio::test]
async fn checks_out_with_git_when_the_move_adds_a_name_that_differs_only_in_case_or_accents() {
    for (kept, added) in [
        ("note", "NOTE"),
        ("caf\u{e9}", "cafe\u{301}"),
        ("src/tool.sh", "SRC/other"),
    ] {
        let fixture = Fixture::new();
        fixture.write(kept, "kept\n");
        fixture.commit("kept");
        let base = fixture.stock("base").await;
        fixture.build(&base).await;
        fixture.write("blob", "added\n");
        let blob = fixture.git(&["hash-object", "-w", "blob"]);
        fs::remove_file(fixture.repo.join("blob")).unwrap();
        // Through the index alone: such a volume cannot hold both.
        let entry = format!("100644,{blob},{added}");
        fixture.git(&[
            "-c",
            "core.precomposeunicode=false",
            "update-index",
            "--add",
            "--cacheinfo",
            &entry,
        ]);
        fixture.git(&["commit", "-qm", "added"]);
        let (_, with_git) = fixture.create_and_see("fast").await;
        assert!(with_git, "{added}");
    }
}

/// Changes the cache while a clone reads it, then expects git's checkout.
async fn a_cache_changed_during_a_clone(change: impl Fn(&Path) + Send + Sync + 'static) {
    let mut fixture = cached().await;
    let files = fixture.cached_files();
    fixture.with_cloner(interrupted(0, move |_| {
        change(&files);
        Ok(())
    }));
    let (created, with_git) = fixture.create_and_see("fast").await;
    assert!(with_git);
    let stock = fixture.stock("stock").await;
    fixture.assert_as_stock(&created, &stock);
}

#[tokio::test]
async fn a_cached_file_changed_during_a_clone_is_not_handed_out() {
    a_cache_changed_during_a_clone(|files| {
        fs::write(files.join("README.md"), "tampered with\n").unwrap();
    })
    .await;
}

#[tokio::test]
async fn a_file_added_to_the_cache_during_a_clone_is_not_handed_out() {
    a_cache_changed_during_a_clone(|files| {
        fs::write(files.join("src/extra.txt"), "extra\n").unwrap();
    })
    .await;
}

/// As a clear or a prune takes an entry away: renamed, then removed.
#[tokio::test]
async fn a_cache_taken_away_during_a_clone_leaves_git_to_check_out() {
    a_cache_changed_during_a_clone(|files| {
        let cache = files.ancestors().nth(3).unwrap();
        fs::rename(cache, cache.with_extension("gone")).unwrap();
    })
    .await;
}

#[tokio::test]
async fn a_build_under_settings_that_changed_meanwhile_is_dropped() {
    let mut fixture = cached().await;
    for index in 0..600 {
        fixture.write(&format!("many/{index}.txt"), "x\n");
    }
    fixture.commit("many files");
    let newer = fixture.stock("newer").await;
    let (repo, env) = (fixture.repo.clone(), fixture.env.clone());
    fixture.with_cloner(interrupted(0, move |_| {
        let status = Command::new("git")
            .args(["config", "core.autocrlf", "true"])
            .current_dir(&repo)
            .env_clear()
            .envs(&env)
            .status()?;
        assert!(status.success());
        Ok(())
    }));
    let built = fixture
        .cache
        .build(&fixture.driver, &newer, fixture.cache.generation(), "0")
        .await;
    assert!(built.is_err());
    assert_eq!(fixture.cached().len(), 1);
}

#[tokio::test]
async fn two_servers_building_on_one_cache_folder_leave_one_whole_entry() {
    let fixture = Fixture::new();
    let stock = fixture.stock("stock").await;
    let other = cache_at(
        &fixture.cache_dir,
        &fixture.root.join("home"),
        cloner(),
        fixture.clock.clone(),
    );
    let _ = tokio::join!(
        fixture.cache.build(&fixture.driver, &stock, 0, "0"),
        other.build(&fixture.driver, &stock, 0, "0"),
    );
    let bucket = only(&fixture.cache_dir);
    let names: Vec<_> = fs::read_dir(&bucket)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
    let (fast, with_git) = fixture.create_and_see("fast").await;
    assert!(!with_git);
    fixture.assert_as_stock(&fast, &stock);
}

#[tokio::test]
async fn a_clear_removes_what_a_killed_one_left_and_nothing_else() {
    let fixture = Fixture::new();
    let caches = fixture.cache_dir.parent().unwrap().to_owned();
    let left = caches.join("worktree-checkouts.trash-12345678-0000-4000-8000-000000000001");
    let others = [
        "worktree-checkouts.trash-notes",
        "worktree-checkouts-backup",
        "other.trash-12345678-0000-4000-8000-000000000001",
    ];
    fs::create_dir_all(left.join("bucket")).unwrap();
    for other in others {
        fs::create_dir_all(caches.join(other)).unwrap();
    }
    fixture.cache.clear().unwrap().await.unwrap();
    // Young, it may be a delete that is at work.
    assert!(left.exists());
    fixture
        .clock
        .advance(std::time::Duration::from_secs(11 * 60))
        .await;
    fixture.cache.clear().unwrap().await.unwrap();
    assert!(!left.exists());
    for other in others {
        assert!(caches.join(other).exists(), "{other}");
    }
}

/// The clean-up of a creation passes over its own lock and no other.
#[tokio::test]
async fn another_creation_s_lock_still_refuses_the_clean_up() {
    let fixture = Fixture::new();
    let worktree = fixture.path("held");
    let folder = worktree.to_string_lossy().into_owned();
    let theirs = "t3-create-12345678-0000-4000-8000-000000000001";
    fixture.git(&[
        "worktree", "add", "-q", "--lock", "--reason", theirs, "-b", "held", &folder,
    ]);
    let request = crate::RemoveWorktree {
        cwd: fixture.repo.clone(),
        path: worktree.clone(),
        force: true,
        allow_untracked: false,
    };
    let own = "t3-create-12345678-0000-4000-8000-000000000002";
    let refused = fixture
        .driver
        .remove_worktree_inner(&request, None, None, Some(own))
        .await;
    assert!(refused.is_err());
    assert!(worktree.join("README.md").exists());
    assert_eq!(
        fs::read_to_string(fixture.record(&worktree).join("locked"))
            .unwrap()
            .trim(),
        theirs
    );
    fixture
        .driver
        .remove_worktree_inner(&request, None, None, Some(theirs))
        .await
        .unwrap();
    assert!(!worktree.exists());
}

/// Git writes a worktree's `index` when all files are there.
#[tokio::test]
async fn a_worktree_without_an_index_is_never_unlocked() {
    let fixture = Fixture::new();
    let worktree = fixture.path("half");
    let folder = worktree.to_string_lossy().into_owned();
    let own = "t3-create-12345678-0000-4000-8000-000000000001";
    fixture.git(&[
        "worktree",
        "add",
        "-q",
        "--no-checkout",
        "--lock",
        "--reason",
        own,
        "-b",
        "half",
        &folder,
    ]);
    fixture
        .driver
        .release_registration(&fixture.repo, own, false)
        .await
        .unwrap();
    assert!(fixture.record(&worktree).join("locked").exists());
}

/// A cancel whose clean-up cannot remove the folder. The lock stays, here
/// also because the index is gone by then: either alone keeps it.
#[tokio::test]
async fn a_removal_that_fails_leaves_the_lock_on() {
    let fixture = Fixture::new();
    let (held, reached) = (fixture.path("held"), fixture.path("reached"));
    fs::create_dir(&held).unwrap();
    hook(
        &fixture,
        "post-checkout",
        &format!(
            "chmod a-w '{}'; : > '{}'; while :; do sleep 1; done",
            held.display(),
            reached.display()
        ),
    );
    let mut request = fixture.request("fast");
    let worktree = held.join("fast");
    request.path = Some(worktree.to_string_lossy().into_owned());
    let made = cancelled_at_the_hook(&fixture, &request, false, &reached).await;
    fs::set_permissions(&held, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(made.unwrap_err().is_cancelled());
    assert!(worktree.join("README.md").exists());
    assert!(fixture.record(&worktree).join("locked").exists());
}

/// As a kill in the middle leaves it: some files have moved aside and the
/// rest cannot.
#[tokio::test]
async fn a_removal_that_stops_in_the_middle_of_the_files_reads_as_half_made() {
    for fast in [false, true] {
        let fixture = cached().await;
        let reached = fixture.path("reached");
        hook(
            &fixture,
            "post-checkout",
            &format!(
                "chmod a-w src; : > '{}'; while :; do sleep 1; done",
                reached.display()
            ),
        );
        let request = fixture.request("fast");
        let made = cancelled_at_the_hook(&fixture, &request, fast, &reached).await;
        let worktree = fixture.path("fast");
        fs::set_permissions(worktree.join("src"), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(made.unwrap_err().is_cancelled());
        let record = fixture.record(&worktree);
        assert!(record.join("locked").exists(), "fast={fast}");
        assert!(!record.join("index").exists(), "fast={fast}");
    }
}

#[tokio::test]
async fn a_folder_that_vanishes_during_a_cancel_leaves_no_record_and_no_branch() {
    let fixture = cached().await;
    let reached = fixture.path("reached");
    for fast in [false, true] {
        hook(
            &fixture,
            "post-checkout",
            &format!(
                "rm -rf \"$(pwd)\"; : > '{}'; while :; do sleep 1; done",
                reached.display()
            ),
        );
        let request = fixture.request("fast");
        let made = cancelled_at_the_hook(&fixture, &request, fast, &reached).await;
        fs::remove_file(&reached).unwrap();
        assert!(made.unwrap_err().is_cancelled());
        assert!(!fixture.git(&["worktree", "list"]).contains("/fast "));
        assert_eq!(
            fixture.git(&["branch", "--list", "fast"]),
            "",
            "fast={fast}"
        );
    }
    // The same branch can be made again.
    fs::remove_file(fixture.repo.join(".git/hooks/post-checkout")).unwrap();
    assert!(fixture.create("fast").await.join("README.md").exists());
}

#[tokio::test]
async fn a_creation_cancelled_during_its_registration_leaves_nothing() {
    let fixture = cached().await;
    let cancel = CancellationToken::new();
    let driver = fixture.driver.with_cancel(cancel.clone());
    let (request, settings) = (fixture.request("fast"), fixture.settings(true));
    let link = fixture.path("fast").join(".git");
    let made = tokio::join!(driver.create_worktree(&request, &settings, None), async {
        while !link.exists() {
            tokio::task::yield_now().await;
        }
        cancel.cancel();
    })
    .0;
    assert!(made.unwrap_err().is_cancelled());
    assert!(!fixture.path("fast").exists());
    assert!(!fixture.git(&["worktree", "list"]).contains("/fast "));
    assert_eq!(fixture.git(&["branch", "--list", "fast"]), "");
}

/// Creates, and cancels once the post-checkout hook says that it runs.
async fn cancelled_at_the_hook(
    fixture: &Fixture,
    request: &NewWorktree,
    fast: bool,
    reached: &Path,
) -> Result<()> {
    let cancel = CancellationToken::new();
    let driver = fixture.driver.with_cancel(cancel.clone());
    let settings = fixture.settings(fast);
    tokio::join!(driver.create_worktree(request, &settings, None), async {
        while !reached.exists() {
            tokio::task::yield_now().await;
        }
        cancel.cancel();
    })
    .0
    .map(drop)
}
