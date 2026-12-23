//! What the import switched off is named, with how to switch it on.

use serde_json::json;
use talia_import::SwitchedOff;
use talia_store::HEAD;
use talia_store::rusqlite::{Connection, params};

use crate::home::Home;

fn project(db: &Connection, id: &str, title: &str, pulls: bool, deleted: bool) {
    db.execute(
        "INSERT INTO projection_projects (project_id, title, workspace_root, scripts_json,
           created_at, updated_at, auto_pull, deleted_at)
         VALUES (?1, ?2, '/' || ?1, '[]', 'then', 'then', ?3, ?4)",
        params![id, title, pulls, deleted.then_some("now")],
    )
    .unwrap();
}

fn task(db: &Connection, title: &str, on: bool, token: Option<&str>) {
    db.execute(
        "INSERT INTO scheduled_tasks (task_id, title, prompt, enabled, schedule_json, project_id,
           workspace_strategy_json, model_selection_json, runtime_mode, interaction_mode,
           created_by, creation_source, created_at, updated_at, last_run_status, webhook_token,
           webhook_secret, run_count)
         VALUES (?1, ?1, 'Do', ?2, '{}', 'on', '{}', '{}', 'full-access', 'default', 'user',
           'web', 'then', 'then', 'never', ?3, ?3, 0)",
        params![title, on, token],
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn projects_tasks_and_webhooks_are_named() {
    let home = Home::at(HEAD).await;
    let settings = json!({"projectSettingsOverrides": {
        "on": {"defaultAutoPull": true},
        "off": {"defaultAutoPull": false},
    }});
    home.write("from/userdata/settings.json", &settings.to_string());
    {
        let db = home.database();
        project(&db, "on", "Shop", false, false);
        project(&db, "off", "Not this one", true, false);
        project(&db, "row", "Only\u{1b}[2J in its row", true, false);
        project(&db, "never", "Nor this one", false, false);
        project(&db, "deleted", "Deleted", true, true);
        task(&db, "Nightly", true, None);
        task(&db, "Paused", false, None);
        task(&db, "On push", true, Some("webhook-token-1"));
        task(&db, "Paused hook", false, Some("webhook-token-2"));
    }
    let report = home.import().await.unwrap();
    let names = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
    assert_eq!(
        report.switched_off,
        SwitchedOff {
            pulling: names(&["Only\u{1b}[2J in its row", "Shop"]),
            pulls_by_default: false,
            tasks: names(&["Nightly", "On push"]),
            webhooks: names(&["On push", "Paused hook"]),
        }
    );
    let text = report.to_string();
    assert!(!text.contains("webhook-token"), "{text}");
    let told = "
Switched off in the copy, as the other app goes on with it. To have it here, switch it off there and on here:
  \"Automatically pull\" of these projects (Settings > Source control, for all or for the project you choose there):
    Only [2J in its row
    Shop
  These scheduled tasks (Settings > Scheduled tasks):
    Nightly
    On push
  The webhooks of these scheduled tasks. Their addresses and secrets are not copied. Edit the task in Settings > Scheduled tasks, enter its secret if it had one, and save: it gets a new address, which whoever calls it needs:
    On push
    Paused hook
";
    assert!(text.contains(told), "{text}");
    // Off is said once, and not again as a setting with its default.
    assert!(!text.contains("AutoPull"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_home_with_nothing_on_says_nothing() {
    let home = Home::at(HEAD).await;
    project(&home.database(), "never", "Quiet", false, false);
    task(&home.database(), "Paused", false, None);
    let text = home.import().await.unwrap().to_string();
    assert!(!text.contains("Switched off"), "{text}");
    assert!(!text.contains("Antigravity"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn pulling_by_default_names_every_project() {
    let home = Home::at(HEAD).await;
    home.write("from/userdata/settings.json", r#"{"defaultAutoPull":true}"#);
    project(&home.database(), "a", "Shop", false, false);
    let report = home.import().await.unwrap();
    assert_eq!(report.switched_off.pulling, ["Shop"]);
    let text = report.to_string();
    assert!(text.contains("and by default for every project"), "{text}");
}
