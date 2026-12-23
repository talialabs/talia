//! The feature as the server assembles it, against what upstream's server
//! answered for the same home (`tests/oracle/usage.mjs`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use anyhow::{Context as _, Result, anyhow, ensure};
use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{App, Feature, Registry, RpcError, RpcRequest, ServerOptions, assemble};
use talia_contracts::ServerSettings;
use talia_kernel::testing::CountingUuids;
use talia_kernel::{Env, SettingsReader};
use talia_prims::ManualClock;
use talia_store::{Options, StateDir, Store};
use talia_usage::{Machine, PriceSource, UsageFeature};

mod first_look;

/// 2026-12-22T00:00:00.000Z
const NOW: i64 = 1_797_897_600_000;
const NOW_TEXT: &str = "2026-12-22T00:00:00.000Z";
const MINUTE: i64 = 60_000;

struct Settings(Mutex<Arc<ServerSettings>>);

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::clone(&self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// A price list that counts how often it is asked for.
#[derive(Default)]
struct List {
    document: Mutex<Option<Value>>,
    asked: AtomicUsize,
}

#[async_trait]
impl PriceSource for List {
    async fn fetch(&self, _: &str, _: &str) -> Option<Value> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.document
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

struct Around {
    clock: ManualClock,
    root: PathBuf,
    settings: Arc<Settings>,
    store: Option<Store>,
}

impl Feature for Around {
    fn name(&self) -> &'static str {
        "around"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<Env>(Arc::new(Env {
            clock: Arc::new(self.clock.clone()),
            uuids: Arc::new(CountingUuids::default()),
        }));
        app.provides::<ServerOptions>(Arc::new(ServerOptions {
            host: None,
            port: 0,
            base_dir: self.root.join("base"),
            state_dir: self.root.join("base/userdata"),
            cwd: self.root.clone(),
            static_dir: None,
            no_browser: true,
            auto_bootstrap_project_from_cwd: false,
        }));
        app.provides::<dyn SettingsReader>(Arc::clone(&self.settings) as _);
        if let Some(store) = &self.store {
            app.provides::<Store>(Arc::new(store.clone()));
        }
    }
}

struct Server {
    _folder: tempfile::TempDir,
    root: PathBuf,
    recorded: Value,
    clock: ManualClock,
    list: Arc<List>,
    settings: Arc<Settings>,
    app: App,
}

fn start(
    root: &Path,
    clock: &ManualClock,
    settings: &Arc<Settings>,
    list: &Arc<List>,
    store: Option<Store>,
) -> Result<App> {
    let machine = Machine {
        home: root.join("home"),
        env: BTreeMap::from([("T3CODE_HOST_ID".into(), "this-machine".into())]),
        hostname: "a-machine".to_owned(),
    };
    let around = Around {
        clock: clock.clone(),
        root: root.to_owned(),
        settings: Arc::clone(settings),
        store,
    };
    let usage = UsageFeature::new(machine, Arc::clone(list) as _);
    assemble(&[&around, &usage]).map_err(|error| anyhow!("{error}"))
}

fn write(file: &Path, bytes: impl AsRef<[u8]>) -> Result<()> {
    std::fs::create_dir_all(file.parent().context("no folder")?)?;
    Ok(std::fs::write(file, bytes)?)
}

impl Server {
    fn new() -> Result<Self> {
        let folder = tempfile::tempdir()?;
        let root = folder.path().canonicalize()?;
        let text =
            include_str!("../fixtures/usage.json").replace("{root}", &root.to_string_lossy());
        let recorded: Value = serde_json::from_str(&text)?;
        for (name, text) in recorded["files"].as_object().into_iter().flatten() {
            write(&root.join(name), text.as_str().context("no text")?)?;
        }
        for (name, text) in recorded["compressed"].as_object().into_iter().flatten() {
            let text = text.as_str().context("no text")?;
            write(&root.join(name), zstd::encode_all(text.as_bytes(), 0)?)?;
        }
        for (name, text) in recorded["programs"].as_object().into_iter().flatten() {
            write(&root.join(name), text.as_str().context("no text")?)?;
            let run = std::os::unix::fs::PermissionsExt::from_mode(0o755);
            std::fs::set_permissions(root.join(name), run)?;
        }
        for (name, statements) in recorded["databases"].as_object().into_iter().flatten() {
            let file = root.join(name);
            std::fs::create_dir_all(file.parent().context("no folder")?)?;
            let database = rusqlite::Connection::open(&file)?;
            for statement in statements.as_array().into_iter().flatten() {
                database.execute(statement.as_str().context("no statement")?, [])?;
            }
        }
        std::os::unix::fs::symlink("second", root.join("home/linked"))?;
        std::fs::create_dir_all(root.join("base/userdata"))?;

        let mut settings = recorded["settings"].clone();
        settings["providerInstances"] = recorded["accounts"].clone();
        let settings = Arc::new(Settings(Mutex::new(Arc::new(serde_json::from_value(
            settings,
        )?))));
        let clock = ManualClock::at(NOW);
        let list = Arc::new(List::default());
        let app = start(&root, &clock, &settings, &list, None)?;
        Ok(Self {
            _folder: folder,
            root,
            recorded,
            clock,
            list,
            settings,
            app,
        })
    }

    /// The server anew on what the last one left.
    async fn restart(&mut self) -> Result<()> {
        for (_, hook) in &self.app.stop {
            hook().await.map_err(|error| anyhow!("{error:?}"))?;
        }
        self.app = start(&self.root, &self.clock, &self.settings, &self.list, None)?;
        Ok(())
    }

    fn set(&self, settings: Value) -> Result<()> {
        *self
            .settings
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Arc::new(serde_json::from_value(settings)?);
        Ok(())
    }

    fn save_prices(&self) -> Result<()> {
        write(
            &self.root.join("base/userdata/usage-model-rates.json"),
            json!({ "fetchedAtMs": NOW, "document": self.recorded["prices"] }).to_string(),
        )
    }

    fn publish(&self, prices: Option<Value>) {
        *self
            .list
            .document
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = prices;
    }

    async fn call(&self, method: &'static str, payload: Value) -> Result<Value, RpcError> {
        self.app.rpc.call(RpcRequest::local(method, payload)).await
    }

    async fn days(&self) -> Result<Value> {
        let input = self.recorded["answers"]["three days"]["input"].clone();
        self.call("server.getUsageSummary", input)
            .await
            .map_err(|error| anyhow!("{error:?}"))
    }
}

/// The same but for the last digits of a sum, which depend on the order in
/// which files were read.
fn same(ours: &Value, theirs: &Value, at: &str) -> Result<()> {
    match (ours, theirs) {
        (Value::Object(ours), Value::Object(theirs)) => {
            let names = |map: &serde_json::Map<String, Value>| {
                map.keys()
                    .cloned()
                    .collect::<std::collections::BTreeSet<_>>()
            };
            ensure!(
                names(ours) == names(theirs),
                "{at}: {ours:?}\nupstream {theirs:?}"
            );
            for (name, value) in ours {
                same(value, &theirs[name], &format!("{at}.{name}"))?;
            }
        }
        (Value::Array(ours), Value::Array(theirs)) => {
            ensure!(
                ours.len() == theirs.len(),
                "{at}: {ours:#?}\nupstream {theirs:#?}"
            );
            for (index, (ours, theirs)) in ours.iter().zip(theirs).enumerate() {
                same(ours, theirs, &format!("{at}[{index}]"))?;
            }
        }
        (Value::Number(a), Value::Number(b)) => {
            let (a, b) = (a.as_f64().context("NaN")?, b.as_f64().context("NaN")?);
            ensure!((a - b).abs() < 1e-9, "{at}: {a}, upstream {b}");
        }
        _ => ensure!(ours == theirs, "{at}: {ours}, upstream {theirs}"),
    }
    Ok(())
}

/// Without what differs from one run to the next.
fn settle(answer: &mut Value) -> Result<()> {
    let map = answer.as_object_mut().context("no object")?;
    assert_eq!(map.remove("readAt"), Some(json!(NOW_TEXT)));
    assert_eq!(map.remove("scanDurationMs"), Some(json!(0)));
    map.remove("revision").context("no revision")?;
    for source in answer["sources"].as_array_mut().into_iter().flatten() {
        source["fingerprint"]["volumeId"] = json!("");
    }
    assert_eq!(answer["pricing"]["fetchedAt"], NOW_TEXT);
    answer["pricing"]["fetchedAt"] = json!("now");
    Ok(())
}

fn cost(answer: &Value) -> f64 {
    let buckets = answer["buckets"].as_array().into_iter().flatten();
    buckets.filter_map(|b| b["costUsd"].as_f64()).sum()
}

#[tokio::test]
async fn the_sums_are_upstreams() -> Result<()> {
    let server = Server::new()?;
    server.save_prices()?;
    for (name, step) in server.recorded["answers"].as_object().context("none")? {
        let answer = server
            .call("server.getUsageSummary", step["input"].clone())
            .await;
        let mut answer = match answer {
            Ok(answer) => answer,
            Err(RpcError::Fail(error)) => {
                assert_eq!(
                    json!([{ "_tag": "Fail", "error": error }]),
                    step["exit"]["cause"]
                );
                continue;
            }
            Err(error) => return Err(anyhow!("{name}: {error:?}")),
        };
        // Asked with the revision it has, a page gets no buckets.
        let mut input = step["input"].clone();
        input["ifRevision"] = answer["revision"].clone();
        let again = server
            .call("server.getUsageSummary", input)
            .await
            .map_err(|error| anyhow!("{name}: {error:?}"))?;
        assert_eq!(again["notModified"], true, "{name}");
        assert_eq!(again["buckets"], json!([]), "{name}");
        assert_eq!(again["revision"], answer["revision"], "{name}");

        settle(&mut answer)?;
        same(&answer, &step["exit"]["value"], name)?;
    }
    Ok(())
}

#[tokio::test]
async fn the_prices_are_fetched_once_a_day_and_kept() -> Result<()> {
    let server = Server::new()?;
    // Without a network the tokens are still counted.
    let offline = server.days().await?;
    assert_eq!(offline["pricing"]["status"], "unavailable");
    let recorded = &server.recorded["answers"]["three days"]["exit"]["value"]["buckets"];
    assert_eq!(
        offline["buckets"].as_array().map(Vec::len),
        recorded.as_array().map(Vec::len)
    );
    let tries = server.list.asked.load(Ordering::SeqCst);
    server.publish(Some(server.recorded["prices"].clone()));
    server.days().await?;
    assert_eq!(
        server.list.asked.load(Ordering::SeqCst),
        tries,
        "not again within a minute"
    );

    server
        .clock
        .advance(Duration::from_millis(u64::try_from(MINUTE)?))
        .await;
    let online = server.days().await?;
    assert_eq!(online["pricing"]["status"], "fresh");
    assert!(cost(&online) > cost(&offline));
    let saved = std::fs::read(server.root.join("base/userdata/usage-model-rates.json"))?;
    let saved: Value = serde_json::from_slice(&saved)?;
    assert_eq!(saved["fetchedAtMs"], NOW + MINUTE);
    assert_eq!(saved["document"], server.recorded["prices"]);

    let tries = server.list.asked.load(Ordering::SeqCst);
    let refreshed = server
        .call("server.refreshUsageRates", json!({}))
        .await
        .map_err(|error| anyhow!("{error:?}"))?;
    assert_eq!(refreshed["status"], "fresh");
    assert_eq!(server.list.asked.load(Ordering::SeqCst), tries);
    Ok(())
}

#[tokio::test]
async fn nothing_is_read_before_it_is_allowed() -> Result<()> {
    let server = Server::new()?;
    *server
        .settings
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Arc::new(serde_json::from_value(json!({}))?);
    let answer = server.days().await?;
    assert_eq!(answer["buckets"], json!([]));
    assert_eq!(answer["sources"], json!([]));
    let codex = |name: &str| server.root.join("home/.codex").join(name);
    assert_eq!(
        answer["accessRequests"],
        json!([
            {
                "instanceId": "claudeAgent",
                "driver": "claudeAgent",
                "provider": "claude",
                "paths": [server.root.join("home/.claude/projects")],
            },
            {
                "instanceId": "codex",
                "driver": "codex",
                "provider": "codex",
                "paths": [
                    codex("sessions"),
                    codex("archived_sessions"),
                    server.root.join("base/userdata/usage/codex-samples/636f646578"),
                ],
            },
        ])
    );
    assert_eq!(server.list.asked.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test]
async fn a_transcript_that_grew_is_read_again() -> Result<()> {
    let server = Server::new()?;
    server.save_prices()?;
    let before = server.days().await?;
    let file = server.root.join("home/second/projects/c/one.jsonl");
    let text = std::fs::read_to_string(&file)?;
    let more = text.replace("msg_", "more_").replace("req_", "more_");
    std::fs::write(&file, format!("{text}{more}"))?;
    let after = server.days().await?;
    assert!((cost(&after) - cost(&before) - 0.0006).abs() < 1e-9);
    // What a deleted transcript said is not forgotten.
    std::fs::remove_file(&file)?;
    let deleted = server.days().await?;
    assert!((cost(&deleted) - cost(&after)).abs() < 1e-9);
    Ok(())
}

#[tokio::test]
async fn what_was_read_is_saved_a_while_after_the_answer() -> Result<()> {
    let server = Server::new()?;
    server.save_prices()?;
    let saved = server.root.join("base/userdata/usage-scan-cache-v21.json");
    server.days().await?;
    assert!(!saved.exists());
    server.clock.advance(Duration::from_secs(2)).await;
    let written = async {
        while !saved.exists() {
            tokio::task::yield_now().await;
        }
    };
    Ok(tokio::time::timeout(Duration::from_secs(30), written).await?)
}

/// A reading that could not read everything does not answer later, without
/// reading again, for the window it was asked about.
#[tokio::test]
async fn a_window_that_was_not_read_whole_is_read_again() -> Result<()> {
    for damaged in [false, true] {
        let server = Server::new()?;
        server.save_prices()?;
        // One account, with all of its folders there: a folder that is missing
        // is never read whole either.
        let mut settings = server.recorded["settings"].clone();
        settings["providerInstances"] =
            json!({ "claudeAgent": server.recorded["accounts"]["claudeAgent"] });
        server.set(settings)?;
        if damaged {
            write(
                &server.root.join("home/.claude/projects/a/bad.jsonl.zst"),
                "no archive",
            )?;
        }
        let mut input = server.recorded["answers"]["three days"]["input"].clone();
        input["awaitRefresh"] = true.into();
        let ask = |input| server.call("server.getUsageSummary", input);
        ask(input.clone())
            .await
            .map_err(|error| anyhow!("{error:?}"))?;
        input["awaitRefresh"] = false.into();
        input["provisional"] = true.into();
        let answer = ask(input).await.map_err(|error| anyhow!("{error:?}"))?;
        let sources = answer["sources"].as_array().context("no sources")?;
        let from_memory = sources.iter().any(|source| source["refreshing"] == true);
        assert_eq!(from_memory, !damaged, "{answer}");
    }
    Ok(())
}

/// Upstream leaves the `CODEX_HOME` of the environment out for an account whose
/// login the server keeps.
#[tokio::test]
async fn a_kept_account_has_its_own_folder() -> Result<()> {
    let server = Server::new()?;
    let codex = |mode: &str| {
        json!({
            "driver": "codex",
            "config": { "setupMode": mode },
            "environment": [
                { "name": "CODEX_HOME", "value": "/elsewhere", "sensitive": false },
            ],
        })
    };
    let settings = json!({ "providerInstances": {
        "codex": codex("existing"), "kept": codex("managed"),
    } });
    *server
        .settings
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Arc::new(serde_json::from_value(settings)?);
    let answer = server.days().await?;
    let of = |id: &str| {
        let mut all = answer["accessRequests"].as_array().into_iter().flatten();
        all.find(|one| one["instanceId"] == id)
            .map(|one| one["paths"][0].clone())
    };
    assert_eq!(of("codex"), Some(json!("/elsewhere/sessions")));
    assert_eq!(
        of("kept"),
        Some(json!(server.root.join("home/.codex/sessions")))
    );
    Ok(())
}

/// The settings of the accounts that upstream was restarted with.
fn kept_settings(server: &Server, days: &Value) -> Value {
    let mut settings = server.recorded["settings"].clone();
    settings["providerInstances"] = server.recorded["kept"]["accounts"].clone();
    settings["usageHistoryRetentionDays"] = days.clone();
    settings
}

/// Asks as upstream was asked at that step, and compares.
async fn step(server: &Server, name: &str) -> Result<Value> {
    let step = &server.recorded["kept"]["answers"][name];
    let days = match step["days"].as_str() {
        Some(unlimited) => json!(unlimited),
        // The test's clock stands, so it needs no days on top for the time
        // since the answers were recorded.
        None => json!(60),
    };
    server.set(kept_settings(server, &days))?;
    let mut answer = server
        .call("server.getUsageSummary", step["input"].clone())
        .await
        .map_err(|error| anyhow!("{name}: {error:?}"))?;
    let whole = answer.clone();
    settle(&mut answer)?;
    same(&answer, &step["exit"]["value"], name)?;
    Ok(whole)
}

/// The two transcripts that are older than any retention tried here.
fn plant_old(server: &Server) -> Result<()> {
    let kept = &server.recorded["kept"];
    let days = kept["oldDays"].as_u64().context("no days")?;
    let then = SystemTime::UNIX_EPOCH + Duration::from_millis(u64::try_from(NOW)?)
        - Duration::from_secs(days * 24 * 60 * 60);
    for (name, text) in kept["files"].as_object().context("no files")? {
        let file = server.root.join(name);
        write(&file, text.as_str().context("no text")?)?;
        std::fs::File::options()
            .write(true)
            .open(&file)?
            .set_modified(then)?;
    }
    Ok(())
}

fn delete(server: &Server) -> Result<()> {
    let deleted = server.recorded["kept"]["deleted"].as_array();
    for name in deleted.context("none")? {
        let path = server.root.join(name.as_str().context("no name")?);
        match path.is_dir() {
            true => std::fs::remove_dir_all(path)?,
            false => std::fs::remove_file(path)?,
        }
    }
    Ok(())
}

fn volumes(answer: &Value) -> Vec<Value> {
    let sources = answer["sources"].as_array().into_iter().flatten();
    sources
        .map(|source| source["fingerprint"]["volumeId"].clone())
        .collect()
}

#[tokio::test]
async fn what_is_kept_over_a_restart_is_upstreams() -> Result<()> {
    let mut server = Server::new()?;
    server.save_prices()?;
    plant_old(&server)?;
    let before = step(&server, "before deleting").await?;

    let muse = server
        .root
        .join("base/userdata/usage-muse-home-cache-v1.json");
    let saved = std::fs::read_to_string(muse)?;
    assert!(saved.contains("muse-home"), "{saved}");
    // Muse's variables can hold keys: only a hash of them is written.
    assert!(!saved.contains("this-machine") && !saved.contains("MUSE_NO_AUTO_UPDATE"));

    delete(&server)?;
    // It is not asked again where its sessions are.
    std::fs::remove_file(server.root.join("home/bin/muse"))?;
    server.restart().await?;
    let after = step(&server, "after deleting").await?;
    assert_eq!(volumes(&after), volumes(&before));

    server.restart().await?;
    step(&server, "for the moment").await?;

    server.restart().await?;
    step(&server, "with a retention").await?;
    server.restart().await?;
    step(&server, "without it again").await?;
    Ok(())
}

#[tokio::test]
async fn what_upstream_saved_is_read() -> Result<()> {
    let server = Server::new()?;
    server.save_prices()?;
    plant_old(&server)?;
    delete(&server)?;
    let saved = server.recorded["kept"]["saved"].as_object();
    for (name, document) in saved.context("nothing")? {
        write(
            &server.root.join("base/userdata").join(name),
            document.to_string(),
        )?;
    }
    step(&server, "after deleting").await?;
    Ok(())
}

#[tokio::test]
async fn the_files_of_older_versions_are_read() -> Result<()> {
    let cases = Server::new()?.recorded["older"]["answers"].clone();
    for name in cases.as_object().context("no cases")?.keys() {
        let mut server = Server::new()?;
        let case = server.recorded["older"]["answers"][name].clone();
        server.save_prices()?;
        plant_old(&server)?;
        delete(&server)?;
        let mtimes = server.recorded["older"]["mtimes"].as_object();
        for (file, at) in mtimes.context("no times")? {
            let at = Duration::from_millis(at.as_u64().context("no time")?);
            std::fs::File::options()
                .write(true)
                .open(server.root.join(file))?
                .set_modified(SystemTime::UNIX_EPOCH + at)?;
        }
        // The recorded documents name the folder of this server.
        let documents = &case["documents"];
        let userdata = server.root.join("base/userdata");
        for (file, document) in documents.as_object().context("no documents")? {
            write(&userdata.join(file), document.to_string())?;
        }
        server.set(kept_settings(&server, &case["days"]))?;
        let mut answer = server
            .call("server.getUsageSummary", case["input"].clone())
            .await
            .map_err(|error| anyhow!("{name}: {error:?}"))?;
        settle(&mut answer)?;
        same(&answer, &case["exit"]["value"], name)?;

        // What was taken is saved as this version's, and the older files go.
        server.restart().await?;
        let left: Vec<String> = std::fs::read_dir(&userdata)?
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|file| file.starts_with("usage-scan-cache"))
            .collect();
        assert_eq!(left, ["usage-scan-cache-v21.json"], "{name}");
        server.set(kept_settings(&server, &case["days"]))?;
        let mut again = server
            .call("server.getUsageSummary", case["input"].clone())
            .await
            .map_err(|error| anyhow!("{name}: {error:?}"))?;
        settle(&mut again)?;
        same(&again, &case["exit"]["value"], name)?;
    }
    Ok(())
}

#[tokio::test]
async fn a_speed_a_rollout_does_not_say_is_the_turns_here() -> Result<()> {
    let mut server = Server::new()?;
    server.save_prices()?;
    let speeds = server.recorded["speeds"].clone();
    for (name, text) in speeds["files"].as_object().context("none")? {
        write(&server.root.join(name), text.as_str().context("no text")?)?;
    }
    let mut settings = server.recorded["settings"].clone();
    settings["providerInstances"] = speeds["accounts"].clone();
    server.set(settings)?;
    let state = StateDir::new(server.root.join("base/userdata"));
    let store = Store::open(Options::new(state.clone())).await?;
    let database = rusqlite::Connection::open(state.database())?;
    for statement in speeds["statements"].as_array().context("none")? {
        database.execute(statement.as_str().context("no statement")?, [])?;
    }
    drop(database);
    let (root, clock) = (server.root.clone(), server.clock.clone());
    server.app = start(&root, &clock, &server.settings, &server.list, Some(store))?;
    let ask = async |server: &Server| {
        let answer = server.call("server.getUsageSummary", speeds["input"].clone());
        answer.await.map_err(|error| anyhow!("{error:?}"))
    };
    let mut answer = ask(&server).await?;
    let told = cost(&answer);
    settle(&mut answer)?;
    same(&answer, &speeds["exit"]["value"], "speeds")?;

    // What was found out is saved: it needs no history again, and stays when
    // the rollout grows.
    server.restart().await?;
    assert!((cost(&ask(&server).await?) - told).abs() < 1e-9);
    for name in speeds["files"].as_object().context("none")?.keys() {
        let file = server.root.join(name);
        let text = std::fs::read_to_string(&file)?;
        write(&file, format!("{text}\n"))?;
    }
    assert!((cost(&ask(&server).await?) - told).abs() < 1e-9);
    Ok(())
}

#[tokio::test]
async fn a_page_that_may_have_an_old_answer_gets_the_last_one() -> Result<()> {
    let server = Server::new()?;
    server.save_prices()?;
    let mut settings = server.recorded["settings"].clone();
    // An answer is only kept when no account still waits to be allowed.
    settings["providerInstances"] = json!({
        "claudeAgent": server.recorded["accounts"]["claudeAgent"],
        "codex": { "driver": "codex", "usageAccess": "denied" },
    });
    server.set(settings.clone())?;
    let mut input = server.recorded["answers"]["three days"]["input"].clone();
    input["maxStaleMs"] = json!(60_000);
    let ask = async |input: &Value| {
        let answer = server.call("server.getUsageSummary", input.clone()).await;
        answer.map_err(|error| anyhow!("{error:?}"))
    };
    // A folder that is missing is never a full answer.
    let first = ask(&input).await?;
    let told = cost(&first);
    let line = json!({
        "type": "assistant", "timestamp": "2026-12-11T12:00:00.000Z", "sessionId": "late",
        "requestId": "r-late",
        "message": { "id": "m-late", "model": "claude-haiku-4-5-20251001",
            "usage": { "input_tokens": 1_000_000, "output_tokens": 1 } },
    });
    write(
        &server.root.join("home/.claude/projects/a/late.jsonl"),
        format!("{line}\n"),
    )?;

    server.clock.advance(Duration::from_secs(60)).await;
    let again = ask(&input).await?;
    assert_eq!(again["readAt"], first["readAt"]);
    assert!((cost(&again) - told).abs() < 1e-9);
    // Not for a page that asks for what is there now, or after other settings.
    let mut now = input.clone();
    now["maxStaleMs"] = json!(0);
    assert!(cost(&ask(&now).await?) > told);

    server.clock.advance(Duration::from_millis(1)).await;
    let later = ask(&input).await?;
    assert_ne!(later["readAt"], first["readAt"]);
    let mut other = settings;
    other["usageModelAliases"] = json!({ "claude-haiku-4-5-20251001": "nothing" });
    server.set(other)?;
    assert_ne!(cost(&ask(&input).await?), cost(&later));
    Ok(())
}
