//! The ids a cloud backend's CLI names for the models, and where turns are
//! sent them, compared with `tests/fixtures/routes.json`.

use std::path::Path;

use serde_json::{Value, json};
use talia_claude::catalog::Catalog;
use talia_claude::models::Routes;
use talia_claude::settings::{Instance, Places, parse_instance, set};
use talia_claude_cli::Env;
use talia_model::ModelSelection;

fn fixture() -> Value {
    serde_json::from_str(include_str!("../fixtures/routes.json")).unwrap()
}

#[test]
fn turns_are_sent_the_ids_the_cli_lists() {
    let fixture = fixture();
    let selections = fixture["selections"].as_array().unwrap();
    for (name, list) in fixture["lists"].as_object().unwrap() {
        let bundled = Catalog::bundled();
        let routed = bundled.with_routes(list.as_array().unwrap());
        let routed = routed.as_ref().unwrap_or(bundled);
        let compiled: Vec<Value> = selections
            .iter()
            .map(|selection| {
                let mut selection = selection.clone();
                selection["instanceId"] = "claudeAgent".into();
                let selection: ModelSelection = serde_json::from_value(selection).unwrap();
                let one = routed.compile(&selection);
                json!({"apiModelId": one.api_model_id, "pinnedAlias": one.pinned_alias})
            })
            .collect();
        assert_eq!(json!(compiled), fixture["routed"][name], "{name}");
    }
}

fn write(file: &Path, content: &Value) {
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    match content {
        Value::String(text) => std::fs::write(file, text),
        other => std::fs::write(file, other.to_string()),
    }
    .unwrap();
}

/// Whether the CLI's ids reach a turn of one recorded case.
fn applies(case: &Value, listed: &[Value], root: &Path) -> bool {
    let home = root.join("home");
    for folder in ["state", "repo/.git", "repo/deeper", "home"] {
        std::fs::create_dir_all(root.join(folder)).unwrap();
    }
    if case["worktree"] == true {
        let pointer = format!("gitdir: {}/repo/.git/worktrees/tree\n", root.display());
        write(&root.join("tree/.git"), &pointer.into());
        let common = root.join("repo/.git/worktrees/tree/commondir");
        write(&common, &"../..\n".into());
    }
    let config = home.join(".claude");
    if let Some(user) = case.get("user") {
        write(&config.join("settings.json"), user);
    }
    for (file, content) in case["files"].as_object().unwrap() {
        write(&root.join(file), content);
    }

    let own_home = match case["customHome"] == true {
        true => config.display().to_string(),
        false => String::new(),
    };
    let (settings, _) = parse_instance(&json!({"config": {"homePath": own_home}})).unwrap();
    let mut env = Env::new();
    set(&mut env, "HOME", home.display().to_string());
    set(&mut env, "CLAUDE_CONFIG_DIR", config.display().to_string());
    let places = Places {
        home,
        managed: root.join("managed"),
    };
    let instance = Instance::new(settings, &[], &env, places);
    let key = |folder: &str| instance.model_settings_key(root.join(folder).to_str());

    let routes = Routes::default();
    routes.record(listed.to_vec(), key("state"));
    let cwd = case["cwd"].as_str().unwrap_or("repo");
    let launch = case.get("launch").and_then(Value::as_object);
    routes
        .apply(Catalog::bundled(), launch, || key(cwd))
        .is_some()
}

#[test]
fn the_clis_ids_reach_the_folders_upstream_sends_them_in() {
    let fixture = fixture();
    let listed = fixture["lists"]["bedrock"].as_array().unwrap();
    let cases = fixture["cases"].as_array().unwrap();
    assert!(cases.len() > 20);
    let mut wrong = String::new();
    for case in cases {
        let temp = tempfile::tempdir().unwrap();
        let ours = applies(case, listed, &temp.path().canonicalize().unwrap());
        if ours != case["applies"] {
            wrong += &format!("{}: ours {ours}\n", case["name"]);
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}
