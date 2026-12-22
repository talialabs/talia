//! The ids a cloud backend's CLI names for the models, and where turns are
//! sent them, compared with `tests/fixtures/routes.json`.

use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_claude::ClaudeModels;
use talia_claude::catalog::Catalog;
use talia_claude::models::Routes;
use talia_claude::settings::{Instance, Places, parse_instance, set};
use talia_claude_cli::Env;
use talia_claude_cli::fake::Script;
use talia_model::ModelSelection;

use crate::session::{Scripts, Session, Setup};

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

#[tokio::test]
async fn a_session_starts_the_cli_with_the_id_it_listed() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    // As the check of the instance leaves it.
    let (settings, _) = parse_instance(&json!({})).unwrap();
    let mut env = Env::new();
    set(&mut env, "HOME", dir.join("home").display().to_string());
    let places = Places {
        home: dir.join("home"),
        managed: dir.join("managed"),
    };
    let probe = Instance::new(settings, &[], &env, places);
    let listed = fixture()["lists"]["bedrock"].as_array().unwrap().clone();
    let models = Arc::new(ClaudeModels::bundled());
    let key = probe.model_settings_key(dir.join("state").to_str());
    models.routes("claudeAgent").record(listed, key);

    let init = json!({"type": "system", "subtype": "init", "uuid": "u"});
    let result = json!({"type": "result", "subtype": "success", "is_error": false,
        "uuid": "r", "result": ""});
    let scripts = Scripts::default();
    let script = Script::new().initialize().expect_user();
    scripts.push(script.send(init).send(result));
    let setup = Setup {
        selection: json!({"model": "claude-opus-5-5"}),
        models: Some(models),
        ..Setup::default()
    };
    let mut session = Session::open(dir, setup, scripts).await;
    session.start(&json!({"text": "Hello"})).await;
    session.terminal().await;
    let args = &session.scripts.played.commands()[0].args;
    assert!(args.contains(&"--model=opus".to_owned()), "{args:?}");
}
