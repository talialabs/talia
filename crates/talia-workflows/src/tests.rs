//! What a review found: ways for a step to run twice, and their neighbours.

use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::ExitStatusExt as _;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use talia_kernel::testing::CountingUuids;
use talia_kernel::{Env, WorkflowFilter};
use talia_prims::ManualClock;
use talia_prims::Zone;
use talia_store::{Options, StateDir, Store};
use tempfile::TempDir;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;

use crate::definitions::Definitions;
use crate::engine::{ASK_LIMIT, Engine, Outside, RunError};
use crate::exec::{Exec, Folder};
use crate::host::{Host, HostError};
use crate::{runs, store};

mod agent;
mod forge;
mod hooks;
mod milestones;
mod opened;
mod pools;
mod prune;
mod separators;
mod steps;
mod triggers;
mod waiting;

/// A step that holds the whole host until the file `gate` is there.
const BLOCKS: &str = r#"Effect.sync(() => {
  appendFileSync(dir + "/log", "x");
  execFileSync("sh", ["-c", 'while [ ! -e "$0" ]; do sleep 0.02; done', dir + "/gate"]);
})"#;

/// A step that waits for the file `gate` and can be interrupted meanwhile.
const WAITS: &str = r#"Effect.gen(function* () {
  appendFileSync(dir + "/log", "x");
  while (!existsSync(dir + "/gate")) yield* Effect.sleep("20 millis");
})"#;

fn env(clock: &ManualClock) -> Arc<Env> {
    Arc::new(Env {
        clock: Arc::new(clock.clone()),
        uuids: Arc::new(CountingUuids::default()),
    })
}

/// A program in `home` that runs `script` where `node` is started.
fn program(home: &TempDir, script: &str) -> Exec {
    let path = home.path().join("node");
    let answers = "[ \"$1\" = -p ] && echo '22.18.0 true' && exit";
    std::fs::write(&path, format!("#!/bin/sh\n{answers}\n{script}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    Exec::new(Some(path.into()), home.path())
}

/// Waits for what another process does.
async fn until(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..1000 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{what} never came");
}

struct World {
    home: TempDir,
    clock: ManualClock,
    env: Arc<Env>,
    exec: Exec,
    store: Store,
    host: Arc<Host>,
    definitions: Arc<Definitions>,
    engine: Arc<Engine>,
    /// What the engine of the next restart reads and acts through.
    outside: Outside,
}

/// One workflow `t` of `version` whose one step is `step`, loaded. `None`
/// where no Node.js can run it: CI installs one, and there it must be.
async fn world(step: &str, version: &str) -> Option<World> {
    let source = format!(
        r#"import {{ appendFileSync, existsSync }} from "node:fs";
import {{ execFileSync }} from "node:child_process";
const {{ workflow, step }} = T3;
export default workflow(
  "t",
  {{ version: {version}, payload: Schema.Struct({{ dir: Schema.String }}) }},
  Effect.fn(function* ({{ dir }}) {{
    yield* step("held", {{ returns: Schema.Void }}, {step});
  }}),
);
"#
    );
    world_of(&source).await
}

/// The file `t.ts` with `source`, which defines a workflow `t`, loaded.
async fn world_of(source: &str) -> Option<World> {
    let home = tempfile::tempdir().unwrap();
    let exec = Exec::new(std::env::var_os("TALIA_NODE"), home.path());
    if let Err(unfit) = exec.check().await {
        assert!(std::env::var_os("CI").is_none(), "no Node.js: {unfit:?}");
        eprintln!("skipped: no Node.js runs definitions here");
        return None;
    }
    let workflows = home.path().join("workflows");
    std::fs::create_dir(&workflows).unwrap();
    std::fs::write(workflows.join("t.ts"), source).unwrap();

    let clock = ManualClock::at(0);
    let env = env(&clock);
    let state = StateDir::new(home.path().join("userdata"));
    let store = Store::open(Options::new(state)).await.unwrap();
    runs::prepare(&store).await.unwrap();
    let served = serve(home.path(), &exec, &env, &store, Outside::default()).await;
    let (host, definitions, engine) = served;
    Some(World {
        home,
        clock,
        env,
        exec,
        store,
        host,
        definitions,
        engine,
        outside: Outside::default(),
    })
}

/// What a server has of workflows over what is on disk.
async fn serve(
    home: &Path,
    exec: &Exec,
    env: &Arc<Env>,
    store: &Store,
    outside: Outside,
) -> (Arc<Host>, Arc<Definitions>, Arc<Engine>) {
    let host = Arc::new(Host::new(exec.clone(), env.clone()));
    let folder = Folder::new(&home.join("workflows"));
    let definitions = Arc::new(Definitions::new(folder, host.clone(), store.clone()));
    let engine = Engine::new(
        store.clone(),
        env.clone(),
        host.clone(),
        definitions.clone(),
        broadcast::channel(256).0,
        Zone::utc(),
        outside,
    );
    definitions.reload().await;
    assert!(engine.registered().latest("t").is_some(), "t is not loaded");
    (host, definitions, engine)
}

impl World {
    /// The server stops and another takes over what it left.
    async fn restart(&mut self) {
        self.engine.stop().await;
        let (host, definitions, engine) = serve(
            self.home.path(),
            &self.exec,
            &self.env,
            &self.store,
            self.outside.clone(),
        )
        .await;
        self.host = host;
        self.definitions = definitions;
        self.engine = engine;
        self.engine.reloaded().await.unwrap();
    }

    fn input(&self) -> Value {
        json!({ "dir": self.home.path().to_str().unwrap() })
    }

    async fn start(&self, key: &str) -> String {
        self.engine.start("t", self.input(), key).await.unwrap()
    }

    /// What the steps wrote: an `x` for each time one ran.
    fn log(&self) -> String {
        std::fs::read_to_string(self.home.path().join("log")).unwrap_or_default()
    }

    async fn logged(&self, text: &str) {
        until(text, || self.log().len() >= text.len()).await;
    }

    fn open(&self) {
        std::fs::write(self.home.path().join("gate"), "").unwrap();
    }

    async fn status(&self, run_id: &str) -> String {
        let run_id = run_id.to_owned();
        self.engine
            .store
            .read(move |conn| store::run(conn, &run_id))
            .await
            .unwrap()
            .unwrap()
            .status
    }

    async fn reaches(&self, run_id: &str, status: &str) {
        for _ in 0..1000 {
            if self.status(run_id).await == status {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{status} never came: {}", self.status(run_id).await);
    }

    /// Asks the host something larger than its pipe holds.
    fn ask_much(&self) -> JoinHandle<Result<Value, HostError>> {
        let engine = self.engine.clone();
        let definition = engine.registered().latest("t").unwrap().clone();
        let much = json!({ "input": { "dir": "x".repeat(1 << 20) } });
        tokio::spawn(async move {
            engine
                .ask(&definition, "validate", much, Some(ASK_LIMIT))
                .await
        })
    }

    /// Lets the server's time pass until `task` is over.
    async fn advancing<T>(&self, task: JoinHandle<T>) -> T {
        for _ in 0..500 {
            if task.is_finished() {
                return task.await.unwrap();
            }
            self.clock.advance(ASK_LIMIT).await;
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("it never ended");
    }
}

#[tokio::test]
async fn a_late_answer_is_refused_and_the_step_goes_on() {
    let Some(world) = world(BLOCKS, "1").await else {
        return;
    };
    let run = world.start("k").await;
    world.logged("x").await;

    let answer = world.advancing(world.ask_much()).await;
    assert!(matches!(answer, Err(HostError::Late(_))), "{answer:?}");

    world.open();
    world.reaches(&run, "completed").await;
    world.engine.sweep().await.unwrap();
    assert_eq!(world.log(), "x");
    assert_eq!(world.host.started(), 1);
}

#[tokio::test]
async fn stopping_does_not_wait_for_a_blocked_host() {
    let Some(world) = world(BLOCKS, "1").await else {
        return;
    };
    world.start("k").await;
    world.logged("x").await;
    let asked = world.ask_much();

    let engine = world.engine.clone();
    let stopped = tokio::spawn(async move { engine.stop().await });
    world.advancing(stopped).await;
    assert!(world.advancing(asked).await.is_err());

    // What still asks, as a webhook on its way does, starts no other host.
    let late = world.engine.start("t", world.input(), "late").await;
    assert!(
        matches!(late, Err(RunError::Host(HostError::Closed))),
        "{late:?}"
    );
    assert_eq!(world.host.started(), 1);
    // The step ends with its host: let what it started end too.
    world.open();
}

#[tokio::test]
async fn after_the_host_dies_a_step_is_tried_once_more_and_not_twice() {
    let Some(world) = world(WAITS, "1").await else {
        return;
    };
    let first = world.start("one").await;
    let second = world.start("two").await;
    world.logged("xx").await;

    world.host.crash().await;
    for _ in 0..200 {
        world.engine.sweep().await.unwrap();
        if world.log().len() >= 4 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // What the new loads lead to, once the steps are under way again.
    world.engine.reloaded().await.unwrap();
    // Long enough for a pass that was wrongly ended to be started again.
    tokio::time::sleep(Duration::from_secs(1)).await;
    world.open();
    world.reaches(&first, "completed").await;
    world.reaches(&second, "completed").await;
    assert_eq!(world.log(), "xxxx");
    // One load when it was turned on, and one for the new host.
    assert_eq!(world.engine.registered().latest("t").unwrap().load, 2);
}

#[tokio::test]
async fn a_step_that_inherits_stdio_cannot_read_the_requests() {
    // Its stdin is empty, and the requests' descriptor is not passed on.
    let inherits = r#"Effect.sync(() => {
  execFileSync("sh", ["-c", "cat; cat <&3; :"], { stdio: "inherit" });
})"#;
    let Some(world) = world(inherits, "1").await else {
        return;
    };
    let run = world.start("k").await;
    world.reaches(&run, "completed").await;
}

#[tokio::test]
async fn a_version_that_is_no_integer_is_read_and_keeps_its_file() {
    let fails = r#"Effect.die(new Error("not yet"))"#;
    let Some(world) = world(fails, "1.5").await else {
        return;
    };
    let run = world.start("k").await;
    world.reaches(&run, "paused").await;
    world.engine.sweep().await.unwrap();

    let removed = world.definitions.remove("t.ts").await;
    assert!(!removed.changed);
    let said = &removed.problems[0].message;
    assert!(
        said.starts_with("t@1.5 is no longer defined, and 1 of its runs has not ended"),
        "{said}"
    );

    // Runs that cannot be read keep every file.
    world
        .engine
        .store
        .write(|tx| -> talia_store::Result<()> {
            tx.execute_batch("UPDATE workflow_runs SET version = 'unreadable'")?;
            Ok(())
        })
        .await
        .unwrap();
    let removed = world.definitions.remove("t.ts").await;
    assert!(!removed.changed);
    let said = &removed.problems[0].message;
    assert!(said.contains("could not be read"), "{said}");
}

/// Before 23 Node.js does not give such a file the name `module.exports`, by
/// which upstream knows it. `TALIA_NODE` says which one runs this.
#[tokio::test]
async fn a_file_without_import_or_export_is_a_definition() {
    let defined = r#"
T3.workflow("t", { version: 1, payload: Schema.Struct({}) }, Effect.fn(function* () {}));
"#;
    let Some(world) = world_of(defined).await else {
        return;
    };
    let read = world.definitions.read().await;
    assert_eq!(read.files[0].workflows, ["t@1"]);

    // What a file exports has to be a workflow, in either form.
    for exported in ["module.exports = { a: 1 };", "export default {};"] {
        let refused = world.definitions.save("t.ts", exported).await;
        assert!(!refused.changed);
        let said = &refused.problems[0].message;
        assert!(
            said.starts_with("The default export is not a workflow or a list of them."),
            "{said}"
        );
    }
}

#[tokio::test]
async fn a_new_host_ends_what_a_dead_server_left() {
    let home = tempfile::tempdir().unwrap();
    let exec = program(&home, "exec sleep 30");
    // The host of a server that died, which nothing else ends.
    let mut left = exec.start("marker", "its-mark").unwrap();

    let host = Arc::new(Host::new(exec, env(&ManualClock::at(0))));
    let asking = host.clone();
    let asked = tokio::spawn(async move { asking.request("x", Map::new(), None).await });
    let status = tokio::time::timeout(Duration::from_secs(5), left.wait())
        .await
        .expect("the old host still runs")
        .unwrap();
    assert_eq!(status.signal(), Some(9));
    host.close().await;
    assert!(asked.await.unwrap().is_err());
}

#[tokio::test]
async fn a_group_without_the_mark_is_left_alone() {
    let home = tempfile::tempdir().unwrap();
    let exec = program(&home, "exit 0");
    let mut other = tokio::process::Command::new("sleep")
        .arg("30")
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let record = home.path().join("workflow-host");
    std::fs::create_dir(&record).unwrap();
    let group = other.id().unwrap();
    std::fs::write(record.join("group"), format!("{group} its-mark")).unwrap();

    exec.end_left().await;
    let ended = tokio::time::timeout(Duration::from_millis(300), other.wait()).await;
    assert!(ended.is_err(), "it was not ours to end: {ended:?}");
}

/// The way a Mac is asked, tried on Linux: a Mac hides the environment of the
/// programs this test starts.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_mark_is_found_without_proc() {
    let home = tempfile::tempdir().unwrap();
    let exec = program(&home, "exec sleep 30");
    let mut host = exec.start("marker", "its-mark").unwrap();
    let group = |child: &tokio::process::Child| {
        let id = i32::try_from(child.id().unwrap()).unwrap();
        rustix::process::Pid::from_raw(id).unwrap()
    };
    let mut other = tokio::process::Command::new("sleep")
        .arg("30")
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let marked = crate::exec::marked_without_proc;
    assert!(marked(group(&host), "TALIA_WORKFLOW_HOST=its-mark"));
    assert!(!marked(group(&host), "TALIA_WORKFLOW_HOST=another"));
    assert!(!marked(group(&other), "TALIA_WORKFLOW_HOST=its-mark"));
    host.kill().await.unwrap();
    other.kill().await.unwrap();
}

/// The queries behind `t3_workflow`; no Node.js is needed.
#[tokio::test]
async fn an_outside_client_lists_the_runs_it_asks_for_and_keeps_values() {
    let home = tempfile::tempdir().unwrap();
    let state = StateDir::new(home.path().join("userdata"));
    let store = Store::open(Options::new(state)).await.unwrap();
    runs::prepare(&store).await.unwrap();
    store
        .write(|tx| {
            let rows = [
                (
                    "a",
                    "completed",
                    r#"["x"]"#,
                    "https://example.com/1",
                    "01",
                    "NULL",
                ),
                (
                    "b",
                    "skipped",
                    r#"["x"]"#,
                    "https://example.com/2",
                    "02",
                    "NULL",
                ),
                ("c", "failed", "[]", "https://example.com/1", "03", "NULL"),
                // Skipped, but another run invoked it.
                ("d", "skipped", "[]", "https://example.com/3", "04", "'a'"),
            ];
            for (id, status, tags, url, day, parent) in rows {
                tx.execute_batch(&format!(
                    "INSERT INTO workflow_runs (run_id, workflow, version, engine_tag, \
                     idempotency_key, title, status, started_at, updated_at, tags_json, \
                     subject_url, parent_run_id) VALUES ('{id}', 't', 1, 't@1', '{id}', \
                     '{id}', '{status}', '2026-01-{day}', '2026-01-{day}', '{tags}', '{url}', \
                     {parent})"
                ))?;
            }
            store::keep(tx, "flags/a", Some("1"), "now")?;
            store::keep(tx, "flags/b", Some("2"), "now")?;
            store::keep(tx, "flags/b", Some("3"), "later")?;
            store::keep(tx, "flags%", Some("4"), "now")?;
            store::keep(tx, "gone", Some("5"), "now")?;
            store::keep(tx, "gone", None, "now")
        })
        .await
        .unwrap();

    let ids = |filter: WorkflowFilter, top: Option<bool>| {
        let store = store.clone();
        async move {
            let rows = store
                .read(move |conn| store::listed(conn, &filter, top))
                .await
                .unwrap();
            rows.into_iter().map(|row| row.run_id).collect::<String>()
        }
    };
    let all = WorkflowFilter::default;
    let some = |set: fn(&mut WorkflowFilter)| {
        let mut filter = WorkflowFilter::default();
        set(&mut filter);
        filter
    };
    assert_eq!(ids(all(), None).await, "dcba");
    assert_eq!(ids(all(), Some(false)).await, "dca");
    assert_eq!(ids(all(), Some(true)).await, "b");
    let failed = some(|it| it.status = Some("failed".to_owned()));
    assert_eq!(ids(failed, None).await, "c");
    let tagged = some(|it| it.tag = Some("x".to_owned()));
    assert_eq!(ids(tagged, None).await, "ba");
    let about = some(|it| it.subject = Some("https://example.com/1".to_owned()));
    assert_eq!(ids(about, None).await, "ca");
    let after = some(|it| {
        it.before = Some("c".to_owned());
        it.limit = Some(1);
    });
    assert_eq!(ids(after, None).await, "b");

    let kept = store
        .read(|conn| store::stored(conn, "flags/"))
        .await
        .unwrap();
    let kept: Vec<(&str, &str)> = kept.iter().map(|(k, v)| (&**k, &**v)).collect();
    assert_eq!(kept, [("flags/a", "1"), ("flags/b", "3")]);
    let every = store.read(|conn| store::stored(conn, "")).await.unwrap();
    assert_eq!(every.len(), 3);
}
