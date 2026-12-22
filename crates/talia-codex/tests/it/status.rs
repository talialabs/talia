//! What the settings page is told about an account.

use serde_json::json;
use talia_kernel::DriverFactory;

use crate::codex::{factory, from};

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
            // These three are asked at once.
            for _ in 0..3 {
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
