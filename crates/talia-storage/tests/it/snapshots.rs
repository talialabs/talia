//! The undo snapshots of deleted threads, against what upstream's cleanup left
//! of the same rows and repositories, and what only talia keeps.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use anyhow::{Context as _, Result, ensure};
use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};
use talia_git::{GitDriver, GitSettings, checkpoint_ref, pre_rewind_ref, rewound_ref};
use talia_kernel::testing::CountingUuids;
use talia_kernel::{
    DispatchError, DispatchOptions, Dispatched, Dispatcher, ImportedWork, KeyedLocks, ThreadGuard,
    cause,
};
use talia_model::ThreadId;
use talia_storage::snapshots::{Cleaned, Doomed, Snapshots};
use talia_store::rusqlite::{params_from_iter, types};
use talia_store::{Options, Query as _, StateDir, Store};
use tokio_util::sync::CancellationToken;

use crate::fixture::Server;

#[derive(Deserialize)]
struct Recorded {
    setup: String,
    rows: Vec<(String, BTreeMap<String, Value>)>,
    before: Left,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
struct Step {
    name: String,
    #[serde(default)]
    sql: Vec<String>,
    left: Left,
}

/// The refs in both repositories and the scopes that still have rows.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct Left {
    repo: BTreeSet<String>,
    many: BTreeSet<String>,
    checkpoints: BTreeSet<String>,
    checkpoint_scopes: BTreeSet<String>,
}

pub struct Locks(pub Arc<KeyedLocks<ThreadId>>);

#[async_trait]
impl Dispatcher for Locks {
    async fn dispatch(
        &self,
        command: talia_model::Command,
        _: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        Err(DispatchError::failed(&command, cause("not here")))
    }

    async fn lock_thread(&self, thread_id: &ThreadId) -> ThreadGuard {
        self.0.thread(thread_id.clone()).await
    }
}

struct Imported(&'static str);

impl ImportedWork for Imported {
    fn has_thread(&self, thread: &ThreadId) -> bool {
        thread.as_str() == self.0
    }

    fn has_native_session(&self, _: &str) -> bool {
        false
    }

    fn has_folder(&self, _: &Path) -> bool {
        false
    }
}

struct World {
    _directory: tempfile::TempDir,
    root: PathBuf,
    recorded: Recorded,
    locks: Arc<KeyedLocks<ThreadId>>,
    snapshots: Snapshots,
}

fn git(program: &Path, root: &Path) -> GitDriver {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let environment: [(OsString, OsString); 3] = [
        ("PATH".into(), path),
        ("HOME".into(), root.into()),
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
    ];
    let mut settings = GitSettings::new(environment.into_iter().collect());
    settings.program = program.to_owned();
    GitDriver::new(settings, Arc::new(CountingUuids::default()))
}

impl World {
    async fn new() -> Result<Self> {
        let text = include_str!("../upstream/expected/snapshots.json");
        let recorded: Recorded = serde_json::from_str(text)?;
        let directory = tempfile::tempdir()?;
        let root = directory.path().canonicalize()?;
        let state = root.join("state");
        std::fs::create_dir(&state)?;
        let store = Store::open(Options::new(StateDir::new(&state))).await?;
        let locks = Arc::default();
        let world = Self {
            snapshots: Snapshots {
                store,
                git: git(Path::new("git"), &root),
                dispatcher: Arc::new(Locks(Arc::clone(&locks))),
                imported: None,
            },
            _directory: directory,
            root,
            recorded,
            locks,
        };
        world.sh(&world.recorded.setup)?;
        for (table, row) in &world.recorded.rows {
            let names: Vec<&str> = row.keys().map(String::as_str).collect();
            let places = vec!["?"; names.len()].join(", ");
            let sql = format!(
                "INSERT INTO {table} ({}) VALUES ({places})",
                names.join(", ")
            );
            let root = world.root.to_string_lossy().into_owned();
            let values = row.values().map(|value| match value {
                Value::Null => types::Value::Null,
                Value::Number(number) => types::Value::Integer(number.as_i64().unwrap_or(0)),
                Value::String(text) => types::Value::Text(text.replace("$ROOT", &root)),
                other => types::Value::Text(other.to_string()),
            });
            let values: Vec<types::Value> = values.collect();
            world.write(sql, values).await?;
        }
        Ok(world)
    }

    async fn write(&self, sql: String, values: Vec<types::Value>) -> Result<()> {
        let write = self
            .snapshots
            .store
            .write(move |tx| tx.run(&sql, params_from_iter(values)));
        write
            .await
            .map(drop)
            .map_err(|error: talia_store::Error| error.into())
    }

    async fn sql(&self, sql: &str) -> Result<()> {
        self.write(sql.to_owned(), Vec::new()).await
    }

    fn sh(&self, script: &str) -> Result<String> {
        let output = Command::new("bash")
            .args(["-euc", script])
            .current_dir(&self.root)
            .env("ROOT", &self.root)
            .env("HOME", &self.root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()?;
        let said = String::from_utf8_lossy(&output.stderr);
        ensure!(output.status.success(), "{script}: {said}");
        Ok(String::from_utf8(output.stdout)?)
    }

    async fn left(&self) -> Result<Left> {
        let refs = |repo: &str| -> Result<BTreeSet<String>> {
            let all = self.sh(&format!("git -C {repo} for-each-ref '--format=%(refname)'"))?;
            Ok(all.lines().map(str::to_owned).collect())
        };
        let scopes = async |table: &str| -> Result<BTreeSet<String>> {
            let sql = format!("SELECT DISTINCT scope_id FROM orchestration_v2_projection_{table}");
            let read = self.snapshots.store.read(move |conn| {
                let mut statement = conn.prepare(&sql)?;
                let rows = statement.query_map([], |row| row.get(0))?;
                Ok::<_, talia_store::Error>(rows.collect::<Result<_, _>>()?)
            });
            Ok(read.await?)
        };
        Ok(Left {
            repo: refs("repo")?,
            many: refs("many")?,
            checkpoints: scopes("checkpoints").await?,
            checkpoint_scopes: scopes("checkpoint_scopes").await?,
        })
    }

    async fn plan(&self) -> Result<Vec<Doomed>> {
        let plan = self.snapshots.plan().await;
        plan.map_err(|error| anyhow::anyhow!("{error}"))
    }

    async fn clean(&self, plan: &[Doomed]) -> Cleaned {
        self.snapshots.clean(plan, &CancellationToken::new()).await
    }

    fn doomed_refs(&self, plan: &[Doomed], thread: &str) -> Vec<String> {
        let repositories = of(plan, thread).map(|it| it.repositories.clone());
        let names = repositories.unwrap_or_default().into_iter();
        names.flat_map(|repository| repository.names).collect()
    }
}

fn of<'a>(plan: &'a [Doomed], thread: &str) -> Option<&'a Doomed> {
    plan.iter().find(|doomed| doomed.thread == thread)
}

/// The names of a thread's refs in the recorded cases.
fn refs_of(thread: &str) -> Vec<String> {
    let at = |ordinal| checkpoint_ref(&format!("scope:{thread}"), ordinal);
    vec![at(0), at(1), format!("{}-start", at(2))]
}

/// Threads whose snapshots or rows stay here and go upstream.
const ONLY_KEPT_HERE: [&str; 2] = ["merge-back-source", "task-of-a-live-parent"];
/// Their rows alone, as the only record of refs that are left.
const ROWS_KEPT_HERE: [&str; 2] = ["strange", "unfinished-undo"];

#[tokio::test(flavor = "multi_thread")]
async fn what_goes_and_stays_is_upstreams_or_more_stays() -> Result<()> {
    let world = World::new().await?;
    let before = world.left().await?;
    assert_eq!(before, world.recorded.before);
    let old = |thread: &str| {
        let row = world.recorded.before.repo.iter();
        let id = base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, thread);
        row.filter(move |name| name.contains(&format!("/{id}/")))
            .cloned()
    };
    for step in &world.recorded.steps {
        for sql in &step.sql {
            world.sql(sql).await?;
        }
        let previous = world.left().await?;
        let plan = world.plan().await?;
        assert_eq!(world.left().await?, previous, "a look deletes nothing");
        let planned = Cleaned {
            refs: { plan.iter().flat_map(|it| &it.repositories) }
                .map(|repository| repository.names.len())
                .sum(),
            scopes: plan.iter().map(|it| it.scopes.len()).sum(),
        };
        let cleaned = world.clean(&plan).await;
        assert_eq!(cleaned, planned, "{}", step.name);

        let mut expected = step.left.clone();
        for thread in ONLY_KEPT_HERE {
            expected.repo.extend(refs_of(thread));
            expected.repo.extend(old(thread));
        }
        for thread in ONLY_KEPT_HERE.iter().chain(&ROWS_KEPT_HERE) {
            expected.checkpoints.insert(format!("scope:{thread}"));
            expected.checkpoint_scopes.insert(format!("scope:{thread}"));
        }
        let of_undo = pre_rewind_ref(&checkpoint_ref("scope:unfinished-undo", 0));
        assert!(expected.repo.contains(&of_undo), "{}", step.name);
        assert_eq!(world.left().await?, expected, "{}", step.name);
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn of_an_imported_thread_only_what_this_server_named_goes() -> Result<()> {
    let mut world = World::new().await?;
    world.snapshots.imported = Some(Arc::new(Imported("deleted")));
    let own = checkpoint_ref("scope:deleted:imported", 4);
    let own = [own.clone(), rewound_ref(&own, "request")];
    let theirs = rewound_ref(&refs_of("deleted")[0], "request");
    for name in own.iter().chain([&theirs]) {
        world.sh(&format!("git -C repo update-ref {name} HEAD"))?;
    }
    let plan = world.plan().await?;
    assert_eq!(world.doomed_refs(&plan, "deleted"), own);
    assert_eq!(of(&plan, "deleted").context("no plan")?.scopes, [""; 0]);
    world.clean(&plan).await;
    let left = world.left().await?;
    assert!(own.iter().all(|name| !left.repo.contains(name)));
    for name in refs_of("deleted").into_iter().chain([theirs]) {
        assert!(
            left.repo.contains(&name),
            "{name} is the other server's too"
        );
    }
    assert!(left.checkpoint_scopes.contains("scope:deleted"));
    assert!(!left.checkpoint_scopes.contains("scope:in-the-project"));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_that_changed_since_the_look_keeps_everything() -> Result<()> {
    let world = World::new().await?;
    let plan = world.plan().await?;
    let threads = "orchestration_v2_projection_threads";
    for change in [
        format!("UPDATE {threads} SET deleted_at = NULL WHERE thread_id = 'deleted'"),
        format!("UPDATE {threads} SET deleted_at = 'anew' WHERE thread_id = 'in-the-project'"),
        "UPDATE orchestration_v2_effect_outbox SET status = 'pending'
         WHERE thread_id = 'effect-failed'"
            .to_owned(),
        format!(
            "UPDATE {threads} SET payload_json =
               '{{\"forkedFrom\":{{\"type\":\"run\",\"threadId\":\"not-by-run\"}}}}'
             WHERE thread_id = 'active'"
        ),
    ] {
        world.sql(&change).await?;
    }
    world.clean(&plan).await;
    let left = world.left().await?;
    for thread in ["deleted", "in-the-project", "effect-failed", "not-by-run"] {
        assert!(of(&plan, thread).is_some(), "{thread} was to go");
        for name in refs_of(thread) {
            assert!(left.repo.contains(&name), "{thread}: {name}");
        }
        let scope = format!("scope:{thread}");
        assert!(left.checkpoints.contains(&scope) && left.checkpoint_scopes.contains(&scope));
    }
    assert!(!left.checkpoint_scopes.contains("scope:source-of-deleted"));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn rows_outlive_refs_that_could_not_all_be_seen_or_deleted() -> Result<()> {
    let mut world = World::new().await?;
    let whole = world.left().await?;
    // One ref of the thread cannot be deleted, so git deletes none.
    let first = refs_of("in-the-project").remove(0);
    world.sh(&format!(
        "mkdir -p $(dirname repo/.git/{first}); touch repo/.git/{first}.lock"
    ))?;
    let plan = world.plan().await?;
    let blocked = of(&plan, "in-the-project").context("no plan")?.clone();
    assert_eq!(blocked.scopes, ["scope:in-the-project"]);
    let cleaned = world.clean(std::slice::from_ref(&blocked)).await;
    assert_eq!(cleaned, Cleaned::default());
    assert_eq!(world.left().await?, whole);
    world.sh(&format!("rm repo/.git/{first}.lock"))?;

    // A listing longer than what is read.
    let program = world.root.join("git");
    std::fs::write(
        &program,
        "#!/bin/bash\ngit \"$@\" || exit\ncase \"$*\" in *for-each-ref*)\n  \
           head -c 17000000 /dev/zero | tr '\\0' 'x';;\nesac\n",
    )?;
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))?;
    let real = std::mem::replace(&mut world.snapshots.git, git(&program, &world.root));
    let plan = world.plan().await?;
    assert!(plan.iter().all(|doomed| doomed.scopes.is_empty()));
    world.clean(&plan).await;
    let left = world.left().await?;
    assert!(!left.repo.contains(&first));
    assert_eq!(left.checkpoint_scopes, whole.checkpoint_scopes);

    // The next look, which sees all, finds nothing left and lets the rows go.
    world.snapshots.git = real;
    world.clean(&world.plan().await?).await;
    let left = world.left().await?;
    assert!(!left.checkpoint_scopes.contains("scope:in-the-project"));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deletion_waits_for_what_else_works_on_the_thread() -> Result<()> {
    let world = World::new().await?;
    let plan = world.plan().await?;
    let doomed = of(&plan, "deleted").context("no plan")?.clone();
    let held = world.locks.thread("deleted".to_owned().try_into()?).await;
    let deletion = world.clean(std::slice::from_ref(&doomed));
    tokio::pin!(deletion);
    tokio::select! {
        biased;
        _ = &mut deletion => anyhow::bail!("did not wait"),
        left = world.left() => assert!(left?.checkpoint_scopes.contains("scope:deleted")),
    }
    // Brought back by who held the thread.
    world
        .sql("UPDATE orchestration_v2_projection_threads SET deleted_at = NULL WHERE thread_id = 'deleted'")
        .await?;
    drop(held);
    assert_eq!(deletion.await, Cleaned::default());
    Ok(())
}

/// What was logged while it lives.
#[derive(Clone, Default)]
pub struct Log(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, line: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("lock").extend(line);
        Ok(line.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Log {
    /// Until what it returns is dropped.
    pub fn listen(&self) -> tracing::subscriber::DefaultGuard {
        let writer = self.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::set_default(subscriber)
    }

    pub fn take(&self) -> String {
        let log = std::mem::take(&mut *self.0.lock().expect("lock"));
        String::from_utf8(log).expect("text")
    }
}

/// Without any rule on, as the whole feature does it.
#[tokio::test]
async fn a_dry_sweep_names_what_the_real_one_deletes() -> Result<()> {
    let log = Log::default();
    let _logs = log.listen();
    for dry_run in [true, false] {
        let server = Server::with(json!({}), dry_run).await?;
        server.thread("gone", 9, json!({})).await?;
        server.thread("live", 9, json!({})).await?;
        let names = [
            server.snapshot("gone").await?,
            server.snapshot("live").await?,
        ];
        server.delete("gone").await?;
        let before = server.snapshots().await?;
        server.run().await?;
        let logged = log.take();
        let left = server.snapshots().await?;
        for name in &names[0][..1] {
            assert!(logged.contains(name), "{logged}");
            assert_eq!(left.0.contains(name), dry_run, "{name}");
        }
        assert!(
            logged.contains("scope:gone") && logged.contains("/root/repo/.git"),
            "{logged}"
        );
        assert!(
            !logged.contains("scope:live") && !logged.contains(&names[1][0]),
            "{logged}"
        );
        assert_eq!(logged.contains("removed undo snapshots"), !dry_run);
        if dry_run {
            assert_eq!(left, before);
        } else {
            assert!(left.0.contains(&names[1][0]));
            assert_eq!(left.1, ["scope:live"]);
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_sweep_knows_which_threads_were_imported() -> Result<()> {
    let server = Server::new(json!({})).await?;
    server.thread("imported", 9, json!({})).await?;
    let names = server.snapshot("imported").await?;
    server.delete("imported").await?;
    server.run().await?;
    let left = server.snapshots().await?;
    assert_eq!(left.0, names[..1], "the first is the other server's too");
    assert_eq!(left.1, ["scope:imported"]);
    Ok(())
}

/// The threads of such a copy live on in the original, and so do their refs.
#[tokio::test]
async fn a_home_inside_a_worktree_deletes_no_snapshots() -> Result<()> {
    let server = Server::new(json!({})).await?;
    server.thread("gone", 9, json!({})).await?;
    server.snapshot("gone").await?;
    server.delete("gone").await?;
    let before = server.snapshots().await?;
    server.sh("echo 'gitdir: elsewhere' > $BASE/../.git")?;
    server.run().await?;
    assert_eq!(server.snapshots().await?, before);
    server.sh("rm $BASE/../.git")?;
    server.run().await?;
    assert_ne!(server.snapshots().await?, before);
    Ok(())
}

/// The other repository's refs go; the rows stay to find the ones that are left.
#[tokio::test(flavor = "multi_thread")]
async fn rows_stay_while_git_fails_in_one_of_two_repositories() -> Result<()> {
    let world = World::new().await?;
    let whole = world.left().await?;
    let name = refs_of("deleted").remove(0);
    world.sh(&format!("git -C many update-ref {name} HEAD"))?;
    let many = world.root.join("many").to_string_lossy().into_owned();
    let further = "UPDATE orchestration_v2_projection_checkpoint_scopes
        SET payload_json = json_set(payload_json, '$.cwd', ?1)
        WHERE thread_id = 'deleted'";
    world.write(further.to_owned(), vec![many.into()]).await?;
    let plan = world.plan().await?;
    let doomed = of(&plan, "deleted").context("no plan")?.clone();
    assert_eq!(doomed.repositories.len(), 2);
    assert_eq!(doomed.scopes, ["scope:deleted"]);

    for repository in ["repo", "many"] {
        let lock = format!("{repository}/.git/{name}.lock");
        world.sh(&format!("mkdir -p $(dirname {lock}); touch {lock}"))?;
        world.clean(std::slice::from_ref(&doomed)).await;
        let left = world.left().await?;
        assert!(
            left.checkpoint_scopes == whole.checkpoint_scopes,
            "{repository}"
        );
        assert!(left.checkpoints == whole.checkpoints, "{repository}");
        world.sh(&format!("rm {lock}"))?;
    }
    // One whose refs cannot be listed.
    world.sh("mv many/.git/HEAD many/.git/away; echo broken > many/.git/HEAD")?;
    let plan = world.plan().await?;
    assert!(of(&plan, "deleted").is_none_or(|doomed| doomed.scopes.is_empty()));
    world.clean(&plan).await;
    let left = world.left().await;
    world.sh("mv many/.git/away many/.git/HEAD")?;
    drop(left);
    assert!(
        world
            .left()
            .await?
            .checkpoint_scopes
            .contains("scope:deleted")
    );
    world.clean(&world.plan().await?).await;
    assert!(
        !world
            .left()
            .await?
            .checkpoint_scopes
            .contains("scope:deleted")
    );
    Ok(())
}

/// What an undo keeps can be the only copy of somebody's work, also when its
/// thread is deleted. Only the mark of one that is done goes with that.
#[tokio::test(flavor = "multi_thread")]
async fn what_an_undo_kept_stays() -> Result<()> {
    let world = World::new().await?;
    // Also of threads that are archived or settled. Deleting a thread cancels the
    // effect of an undo that may still work.
    for sql in [
        "UPDATE orchestration_v2_projection_threads
         SET payload_json = json_set(payload_json, '$.settledOverride', 'settled')
         WHERE thread_id = 'fork'",
        "UPDATE orchestration_v2_effect_outbox SET status = 'cancelled'
         WHERE thread_id = 'effect-running'",
    ] {
        world.sql(sql).await?;
    }
    let deleted = ["deleted", "effect-running"];
    let others = [
        "active",
        "archived",
        "fork",
        "effect-pending",
        "merge-back-source",
    ];
    let any = |thread: &str| checkpoint_ref(&format!("scope:{thread}"), 3);
    let mark = |thread: &str| rewound_ref(&any(thread), "request");
    // No record names these: how a folder was before turns that were undone.
    let unnamed = |thread: &str| checkpoint_ref(&format!("scope:{thread}"), 77);
    let mut kept = BTreeSet::new();
    for thread in others.iter().chain(&deleted) {
        let first = pre_rewind_ref(&any(thread));
        kept.extend(["", "-2", "-13", "-now", "-2-now"].map(|rest| format!("{first}{rest}")));
    }
    kept.extend(others.iter().flat_map(|it| [mark(it), unnamed(it)]));
    let strange = ["-done-", "-done-0123456789abcdeg", "-done-0", "s"];
    let first = pre_rewind_ref(&any("deleted"));
    kept.extend(strange.map(|rest| format!("{first}{rest}")));
    let gone = deleted.map(|it| [mark(it), unnamed(it)]).concat();
    for name in kept.iter().chain(&gone) {
        world.sh(&format!("git -C repo update-ref {name} HEAD"))?;
    }
    let plan = world.plan().await?;
    let why = &of(&plan, "deleted").context("no plan")?.kept;
    assert!(why.iter().any(|it| it.contains("maybe the only copy")));
    world.clean(&plan).await;
    let left = world.left().await?;
    assert!(gone.iter().all(|name| !left.repo.contains(name)));
    let missing: Vec<_> = kept
        .iter()
        .filter(|name| !left.repo.contains(*name))
        .collect();
    assert_eq!(missing, [""; 0]);
    for thread in deleted {
        let scope = format!("scope:{thread}");
        assert!(left.checkpoints.contains(&scope) && left.checkpoint_scopes.contains(&scope));
    }
    assert!(!left.checkpoint_scopes.contains("scope:in-the-project"));
    Ok(())
}

/// A capture or an undo may have been under way when the thread was deleted.
#[tokio::test(flavor = "multi_thread")]
async fn a_ref_that_came_since_the_look_keeps_its_rows() -> Result<()> {
    for late in ["pre-rewind-2", "ordinal/9"] {
        let world = World::new().await?;
        let plan = world.plan().await?;
        let any = refs_of("deleted").remove(0);
        let late = any.replace("ordinal/0", late);
        world.sh(&format!("git -C repo update-ref {late} HEAD"))?;
        world.clean(&plan).await;
        let left = world.left().await?;
        assert!(left.repo.contains(&late) && !left.repo.contains(&any));
        assert!(left.checkpoints.contains("scope:deleted"), "{late}");
        assert!(left.checkpoint_scopes.contains("scope:deleted"), "{late}");
        assert!(!left.checkpoint_scopes.contains("scope:in-the-project"));
    }
    // Nor do they go when that cannot be looked at any more.
    let world = World::new().await?;
    let mut plan = world.plan().await?;
    plan.iter_mut().for_each(|it| it.repositories.clear());
    world.sh("mv repo/.git/HEAD away; echo broken > repo/.git/HEAD")?;
    assert_eq!(world.clean(&plan).await, Cleaned::default());
    Ok(())
}
