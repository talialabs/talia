//! What the settings page is told about an account.

use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use talia_codex_client::{Control, ExitStatus};
use talia_kernel::DriverFactory;
use talia_prims::clock::ManualClock;

use crate::codex::{Codex, factory, factory_with, from};
use crate::play::settle;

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
struct Ends(Arc<AtomicUsize>);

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

async fn tells_skills(codex: &mut Codex, folder: &str, is_new: bool) {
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

    // It ends with the provider too.
    let tells = tells_skills(&mut codexes[2], "/alpha", true);
    let (_, ()) = tokio::join!(status.folder("/alpha", &Value::Null), tells);
    drop(status);
    settle().await;
    assert_eq!((started(), ended()), (3, 3));
}
