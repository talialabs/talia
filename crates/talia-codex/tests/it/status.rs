//! What the settings page is told about an account.

use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::Want;
use talia_codex::CodexFactory;
use talia_kernel::{Cause, DriverFactory, DriverList, ProviderStatus};
use talia_model::ProviderInstanceId;
use talia_provider::ProviderAdapter;
use talia_providers::{Providers, Timeouts};

use crate::codex::{factory, factory_with, from};

/// Codex in the list of drivers, as its feature puts it there.
struct Listed(CodexFactory);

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
    let clock = Arc::new(talia_prims::ManualClock::at(0));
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
