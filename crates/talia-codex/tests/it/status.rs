//! What the settings page is told about an account.

use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use talia_app::Want;
use talia_codex::CodexFactory;
use talia_codex_client::{Control, ExitStatus};
use talia_kernel::{Cause, DriverFactory, DriverList, ProviderStatus};
use talia_model::ProviderInstanceId;
use talia_prims::clock::ManualClock;
use talia_provider::ProviderAdapter;
use talia_providers::{Providers, Timeouts};

use crate::codex::{Codex, factory, factory_with, from};
use crate::play::settle;

/// Codex in the list of drivers, as its feature puts it there.
pub struct Listed(pub CodexFactory);

impl DriverFactory for Listed {
    fn driver(&self) -> &'static str {
        "codex"
    }

    fn adapter(
        &self,
        instance: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Arc<dyn ProviderAdapter>, Cause> {
        self.0.adapter(instance, config)
    }

    fn status(
        &self,
        instance: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Option<Arc<dyn ProviderStatus>>, Cause> {
        self.0.status(instance, config)
    }
}

/// Upstream's manifest rates Codex before 0.149.0 broken, so the server opens
/// no session of one. `talia-sessions` asks the provider list for it.
#[tokio::test]
async fn a_codex_that_is_too_old_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let (factory, _) = factory_with(home.path(), 0, |host| {
        host.spawn = Arc::new(talia_codex_client::spawn);
    });
    let driver: Arc<dyn DriverFactory> = Arc::new(Listed(factory));
    let program = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/old-codex");
    let settings = json!({ "providerInstances": { "codex": {
        "driver": "codex", "config": { "binaryPath": program },
    } } });
    let settings = Arc::new(serde_json::from_value(settings).unwrap());
    let env = [("HOME", home.path().as_os_str())];
    let host = talia_providers::Host {
        env: env.into_iter().map(|(k, v)| (k.into(), v.into())).collect(),
        state_dir: home.path().join("state"),
        managed_dir: home.path().join("managed"),
        timeouts: Timeouts::default(),
        models: Arc::new(talia_claude::ClaudeModels::bundled()),
    };
    let clock = Arc::new(ManualClock::at(0));
    let providers = Providers::new(
        host,
        Arc::new(move || Arc::clone(&settings)),
        Arc::new(move || DriverList(vec![Arc::clone(&driver)])),
        move || Arc::clone(&clock) as Arc<dyn talia_prims::Clock>,
        Want::absent(),
    );
    providers.refresh(None).await;
    assert_eq!(
        providers.refusal("codex").await.as_deref(),
        Some(
            "Codex 0.148.0 does not work with this T3 Code release. Update Codex to >=0.159.0, then retry."
        )
    );
}

/// Limits that could not be read are not limits that there are none of.
#[tokio::test]
async fn a_home_that_cannot_be_made_is_a_failed_reading() {
    let home = tempfile::tempdir().unwrap();
    let (factory, _codexes) = factory(home.path(), 0);
    let config = json!({ "enabled": true,
        "config": { "homePath": "~/.codex", "shadowHomePath": "~/.codex" } });
    let status = factory.status(&from(json!("codex_work")), &config);
    let limits = status.unwrap().unwrap().limits(0).await.unwrap();
    assert_eq!(limits["unavailable"]["reason"], "probeFailed");
    let message = limits["unavailable"]["message"].as_str().unwrap();
    assert!(message.contains("must be different"), "{message}");
}

/// Codex works with a lock of its own, but its user has to know.
#[tokio::test]
async fn a_lock_that_is_not_shared_is_told() {
    let home = tempfile::tempdir().unwrap();
    let lock = home.path().join(".codex-work/mcp-oauth-locks");
    std::fs::create_dir_all(&lock).unwrap();
    let (factory, mut codexes) = factory(home.path(), 2);
    let config = json!({ "enabled": true, "config": { "shadowHomePath": "~/.codex-work" } });
    let status = factory.status(&from(json!("codex_work")), &config);
    let status = status.unwrap().unwrap();
    for codex in &mut codexes {
        let answers = async {
            for (method, result) in [
                ("initialize", json!({ "userAgent": "Codex/0.177.0 (x)" })),
                ("account/read", json!({ "account": { "type": "apiKey" } })),
            ] {
                codex.answers(method, result).await;
            }
            // These four are asked at once.
            for _ in 0..4 {
                let id = codex.request().await["id"].clone();
                codex
                    .say(json!({ "id": id, "result": { "data": [] } }))
                    .await;
            }
        };
        let (snapshot, ()) = tokio::join!(status.check(0), answers);
        assert_eq!(snapshot["auth"]["status"], "authenticated");
        if lock.is_symlink() {
            assert_eq!(snapshot["status"], "ready");
            continue;
        }
        assert_eq!(snapshot["status"], "warning");
        let message = snapshot["message"].as_str().unwrap();
        assert!(message.contains(&lock.display().to_string()), "{message}");
        // The user does as told, and the next check is content.
        std::fs::remove_dir(&lock).unwrap();
    }
    assert!(lock.is_symlink());
}

/// Counts the processes that were ended.
pub struct Ends(pub Arc<AtomicUsize>);

#[async_trait::async_trait]
impl Control for Ends {
    fn pid(&self) -> Option<u32> {
        None
    }
    async fn wait(&self) -> ExitStatus {
        std::future::pending().await
    }
    fn gone(&self) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(std::future::pending())
    }
    async fn stderr_tail(&self) -> String {
        String::new()
    }
    async fn close(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
    fn kill(&self) {}
}

pub async fn tells_skills(codex: &mut Codex, folder: &str, is_new: bool) {
    if is_new {
        let hello = json!({ "userAgent": "Codex/0.177.0 (x)" });
        codex.answers("initialize", hello).await;
    }
    let skill = json!({ "name": format!("in {folder}"), "path": "SKILL.md", "enabled": true });
    let found = json!({ "data": [{ "cwd": folder, "errors": [], "skills": [skill] }] });
    let asked = codex.takes("skills/list", found).await;
    assert_eq!(asked, json!({ "cwds": [folder], "forceReload": true }));
}

/// `CodexProvider.test.ts` 142.
#[tokio::test]
async fn one_codex_tells_the_skills_of_several_folders() {
    let home = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::at(0));
    let ends = Arc::new(AtomicUsize::new(0));
    let mut homes = None;
    let (factory, mut codexes) = factory_with(home.path(), 4, |host| {
        host.env.clock = clock.clone();
        let (spawn, ends) = (Arc::clone(&host.spawn), Arc::clone(&ends));
        let started = Arc::new(Mutex::new(Vec::new()));
        homes = Some(Arc::clone(&started));
        host.spawn = Arc::new(move |command| {
            started.lock().unwrap().push(command.marker.clone());
            let mut connection = spawn(command)?;
            connection.control = Arc::new(Ends(Arc::clone(&ends)));
            Ok(connection)
        });
    });
    let started = || homes.as_ref().unwrap().lock().unwrap().len();
    let ended = || ends.load(Ordering::Relaxed);
    let config = json!({ "enabled": true, "config": {} });
    let status = factory.status(&from(json!("codex")), &config);
    let status = status.unwrap().unwrap();
    let names = |catalog: Option<talia_kernel::FolderCatalog>| {
        let skills = catalog.unwrap().skills;
        let skills = skills.as_array().unwrap().iter();
        skills.map(|it| it["name"].clone()).collect::<Vec<Value>>()
    };
    for (folder, is_new) in [("/alpha", true), ("/beta", false)] {
        let tells = tells_skills(&mut codexes[0], folder, is_new);
        let (catalog, ()) = tokio::join!(status.folder(folder, &Value::Null), tells);
        assert_eq!(names(catalog), [format!("in {folder}")]);
    }
    assert_eq!((started(), ended()), (1, 0));

    // One that is gone is replaced within the same question.
    codexes[0].exits();
    settle().await;
    let tells = tells_skills(&mut codexes[1], "/gamma", true);
    let (catalog, ()) = tokio::join!(status.folder("/gamma", &Value::Null), tells);
    assert_eq!(names(catalog), ["in /gamma"]);
    settle().await;
    assert_eq!((started(), ended()), (2, 1));

    // It stays for thirty seconds after the last question.
    clock.advance(Duration::from_secs(20)).await;
    let tells = tells_skills(&mut codexes[1], "/alpha", false);
    let (_, ()) = tokio::join!(status.folder("/alpha", &Value::Null), tells);
    clock.advance(Duration::from_secs(29)).await;
    settle().await;
    assert_eq!((started(), ended()), (2, 1));
    clock.advance(Duration::from_secs(1)).await;
    settle().await;
    assert_eq!((started(), ended()), (2, 2));

    // One that does not answer in time is not asked again.
    let hello = json!({ "userAgent": "Codex/0.177.0 (x)" });
    let silent = async {
        codexes[2].answers("initialize", hello).await;
        settle().await;
        clock.advance(Duration::from_secs(60)).await;
    };
    let (catalog, ()) = tokio::join!(status.folder("/alpha", &Value::Null), silent);
    assert!(catalog.is_none());
    settle().await;
    assert_eq!((started(), ended()), (3, 3));

    // It ends with the provider too.
    let tells = tells_skills(&mut codexes[3], "/alpha", true);
    let (_, ()) = tokio::join!(status.folder("/alpha", &Value::Null), tells);
    drop(status);
    settle().await;
    assert_eq!((started(), ended()), (4, 4));
}

/// A `codex` that fetches until it is told otherwise.
struct Fetching {
    busy: Arc<AtomicBool>,
    ends: Ends,
}

#[async_trait::async_trait]
impl Control for Fetching {
    fn pid(&self) -> Option<u32> {
        None
    }
    async fn wait(&self) -> ExitStatus {
        std::future::pending().await
    }
    fn gone(&self) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(std::future::pending())
    }
    async fn stderr_tail(&self) -> String {
        String::new()
    }
    async fn close(&self) {
        self.ends.close().await;
    }
    fn kill(&self) {}
    async fn busy(&self) -> bool {
        self.busy.load(Ordering::Relaxed)
    }
}

/// `CodexProvider.ts:716-800`: the check answers, and Codex ends when its
/// plugins are fetched, or after a minute.
#[tokio::test]
async fn a_check_leaves_codex_to_finish_what_it_fetches() {
    let home = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::at(0));
    let ends = Arc::new(AtomicUsize::new(0));
    let busy = Arc::new(AtomicBool::new(true));
    let (factory, mut codexes) = factory_with(home.path(), 2, |host| {
        host.env.clock = clock.clone();
        let (spawn, ends, busy) = (Arc::clone(&host.spawn), ends.clone(), busy.clone());
        host.spawn = Arc::new(move |command| {
            let mut connection = spawn(command)?;
            connection.control = Arc::new(Fetching {
                busy: busy.clone(),
                ends: Ends(ends.clone()),
            });
            Ok(connection)
        });
    });
    let config = json!({ "enabled": true, "config": {} });
    let status = factory.status(&from(json!("codex")), &config);
    let status = status.unwrap().unwrap();
    let signed_out = |method: &str| match method {
        "initialize" => json!({ "userAgent": "Codex/0.177.0 (x)" }),
        _ => json!({ "account": null, "requiresOpenaiAuth": true }),
    };
    for (codex, wait) in codexes.iter_mut().zip([None, Some(60)]) {
        busy.store(true, Ordering::Relaxed);
        let before = ends.load(Ordering::Relaxed);
        let snapshot = tokio::select! {
            snapshot = status.check(0) => snapshot,
            () = codex.answers_all(signed_out) => panic!("Codex was let go"),
        };
        assert_eq!(snapshot["auth"]["status"], "unauthenticated");
        clock.advance(Duration::from_secs(30)).await;
        assert_eq!(ends.load(Ordering::Relaxed), before);
        match wait {
            None => {
                busy.store(false, Ordering::Relaxed);
                clock.advance(Duration::from_millis(500)).await;
            }
            Some(minute) => clock.advance(Duration::from_secs(minute - 30)).await,
        }
        settle().await;
        assert_eq!(ends.load(Ordering::Relaxed), before + 1);
    }
}
