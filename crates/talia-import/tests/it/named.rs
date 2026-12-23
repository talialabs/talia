//! What stays behind, or is only there later, has a word in the report.

use serde_json::{Value, json};
use talia_store::HEAD;

use crate::home::Home;

#[tokio::test(flavor = "multi_thread")]
async fn an_attachment_that_disappears_meanwhile_is_named() {
    let home = Home::at(HEAD).await;
    home.write("from/userdata/attachments/kept.png", "1");
    home.write("from/userdata/attachments/thread/gone.png", "2");
    let gone = home.state().join("attachments/thread/gone.png");
    let deleted = gone.clone();
    let report = home.import_hearing(Box::new(move |step| {
        // The database is copied by now, and the message in it names the file.
        if step.starts_with("Copying attachments") {
            std::fs::remove_file(&deleted).unwrap();
        }
    }));
    let report = report.await.unwrap();
    assert_eq!(report.attachments, 1);
    let why = "deleted while the import ran".to_owned();
    assert_eq!(report.not_copied, [(gone.clone(), why)]);
    let told = format!(
        "\nNot copied:\n  {}: deleted while the import ran\n",
        gone.display()
    );
    assert!(report.to_string().contains(&told), "{report}");
}

#[tokio::test(flavor = "multi_thread")]
async fn threads_in_the_old_format_are_counted() {
    let home = Home::at(HEAD).await;
    let fixture: Value = serde_json::from_str(include_str!("../fixtures/legacy.json")).unwrap();
    let old: i64 = {
        let db = home.database();
        db.execute_batch(fixture["seed"].as_str().unwrap()).unwrap();
        let live = "SELECT COUNT(*) FROM projection_threads WHERE deleted_at IS NULL";
        db.query_row(live, [], |row| row.get(0)).unwrap()
    };
    assert!(old > 1);
    let report = home.import().await.unwrap();
    assert_eq!((report.threads, report.old_threads), (old, old));
    let told = format!(
        "{old} of the threads are in the old format. They appear once talia has started and \
         converted them."
    );
    assert!(report.to_string().contains(&told), "{report}");
    // Without them it says nothing.
    let report = Home::at(HEAD).await.import().await.unwrap();
    assert!(!report.to_string().contains("old format"), "{report}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_codex_account_whose_login_the_app_keeps_is_named() {
    let home = Home::at(HEAD).await;
    let settings = json!({"providerInstances": {
        "codex": {"driver": "codex", "config": {}},
        "codex_work": {"driver": "codex", "displayName": " Work ", "config": {"setupMode": "managed"}},
        "codex_2": {"driver": "codex", "config": {"setupMode": "managed"}},
        "codex_own": {"driver": "codex", "config": {"setupMode": "existing", "homePath": "/own"}},
        "other": {"driver": "claudeAgent", "config": {"setupMode": "managed"}},
    }});
    home.write("from/userdata/settings.json", &settings.to_string());
    let login = "from/userdata/providers/codex/codex_work/shadow/auth.json";
    home.write(login, "a-login");
    let report = home.import().await.unwrap();
    let mut names = report.codex_accounts.clone();
    names.sort();
    assert_eq!(names, ["Work", "codex_2"]);
    let text = report.to_string();
    let told = "Sign in again in Settings > Providers:\n";
    assert!(text.contains(told) && text.contains("\n  Work\n"), "{text}");
    assert!(!home.to().join("userdata/providers").exists());
}
