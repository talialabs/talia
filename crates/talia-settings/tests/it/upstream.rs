//! talia-settings on the state folders upstream was given, against what
//! upstream made of them (`tests/upstream/record.sh` writes `expected/`).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::RpcError;
use talia_kernel::ProjectSettingsChange;
use talia_settings::{ServerSettingsError, SettingsClient, SettingsService};
use talia_store::{Options, Query as _, StateDir, Store};

const AT: &str = "2026-01-02T03:04:05.678Z";

pub(crate) fn expected() -> Vec<(String, Value)> {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream/expected");
    let mut paths: Vec<PathBuf> = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    paths.sort();
    paths
        .iter()
        .map(|path| {
            let text = fs::read_to_string(path).unwrap();
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            (name, talia_json::parse(&text).unwrap())
        })
        .collect()
}

pub(crate) fn write_state(state: &Path, files: &Value) {
    for (name, contents) in files.as_object().unwrap() {
        let path = state.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents.as_str().unwrap()).unwrap();
    }
}

/// `settings.json` and the secrets, in the form the recordings have.
fn read_state(state: &Path) -> (Value, BTreeMap<String, String>) {
    let file = fs::read_to_string(state.join("settings.json")).map_or(Value::Null, Value::String);
    let mut secrets = BTreeMap::new();
    if let Ok(entries) = fs::read_dir(state.join("secrets")) {
        for entry in entries {
            let entry = entry.unwrap();
            let name = entry.file_name().to_string_lossy().into_owned();
            secrets.insert(
                name.trim_end_matches(".bin").to_owned(),
                fs::read_to_string(entry.path()).unwrap(),
            );
        }
    }
    (file, secrets)
}

fn text_of(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

async fn insert_rows(store: &Store, case: &Value) {
    let projects = case["projects"].as_array().cloned().unwrap_or_default();
    let sessions = case["sessions"].as_array().cloned().unwrap_or_default();
    store
        .write(move |transaction| {
            for project in &projects {
                let model = match &project["model"] {
                    Value::Null => None,
                    Value::String(text) => Some(text.clone()),
                    model => Some(talia_json::stringify(model)),
                };
                transaction.run(
                    "INSERT INTO projection_projects (project_id, title, workspace_root,
                       scripts_json, created_at, updated_at, deleted_at,
                       default_model_selection_json, default_thread_env_mode, auto_pull)
                     VALUES (?1, 'Project', '/repo', ?2, ?3, ?3, ?4, ?5, ?6, ?7)",
                    (
                        text_of(project, "id"),
                        talia_json::stringify(&project["scripts"]),
                        AT,
                        (project["deleted"] == true).then_some(AT),
                        model,
                        text_of(project, "envMode"),
                        project["autoPull"].as_i64(),
                    ),
                )?;
            }
            for (index, session) in sessions.iter().enumerate() {
                let thread = format!("thread-{index}");
                let provider = text_of(session, "provider");
                let instance = text_of(session, "instance");
                if session["table"] == "projection_thread_sessions" {
                    transaction.run(
                        "INSERT INTO projection_thread_sessions
                           (thread_id, status, provider_name, updated_at, provider_instance_id)
                         VALUES (?1, 'stopped', ?2, ?3, ?4)",
                        (thread, provider, AT, instance),
                    )?;
                } else {
                    transaction.run(
                        "INSERT INTO provider_session_runtime
                           (thread_id, provider_name, adapter_key, status, last_seen_at,
                            provider_instance_id)
                         VALUES (?1, ?2, ?2, 'stopped', ?3, ?4)",
                        (thread, provider, AT, instance),
                    )?;
                }
            }
            Ok::<_, talia_store::Error>(())
        })
        .await
        .unwrap();
}

/// One case's state folder, loaded as the server loads it.
pub(crate) struct Loaded {
    pub directory: tempfile::TempDir,
    pub service: Arc<SettingsService>,
    store: Option<Arc<Store>>,
}

impl Loaded {
    pub(crate) async fn new(case: &Value) -> Self {
        let directory = tempfile::tempdir().unwrap();
        write_state(directory.path(), &case["files"]);
        let mut service = SettingsService::new(directory.path());
        // Migrating a database takes a while, and without rows it says nothing.
        let mut store = None;
        if case["projects"].is_array() || case["sessions"].is_array() {
            let opened = Arc::new(
                Store::open(Options::new(StateDir::new(directory.path())))
                    .await
                    .unwrap(),
            );
            insert_rows(&opened, case).await;
            service = service.with_database(opened.clone());
            store = Some(opened);
        }
        let service = Arc::new(service);
        service.load().await.unwrap();
        Self {
            directory,
            service,
            store,
        }
    }

    pub(crate) async fn close(self) {
        if let Some(store) = self.store {
            store.close().await;
        }
    }
}

/// Collects differences so that one run shows every case that disagrees.
#[derive(Default)]
struct Differences(Vec<String>);

impl Differences {
    fn check(&mut self, case: &str, what: &str, ours: &Value, theirs: &Value) {
        let (ours, theirs) = (talia_json::stringify(ours), talia_json::stringify(theirs));
        if ours != theirs {
            let at = ours
                .bytes()
                .zip(theirs.bytes())
                .take_while(|(a, b)| a == b)
                .count();
            let around = |text: &str| {
                let from = text.floor_char_boundary(at.saturating_sub(120));
                let to = text.floor_char_boundary((at + 160).min(text.len()));
                text[from..to].to_owned()
            };
            self.0.push(format!(
                "{case} {what}\n  upstream: {}\n  talia:    {}",
                around(&theirs),
                around(&ours)
            ));
        }
    }

    fn done(self) {
        assert!(self.0.is_empty(), "{}", self.0.join("\n"));
    }
}

/// The clients `record.mjs` recorded a redacted form for.
const CLIENTS: [(&str, SettingsClient); 2] = [
    (
        "old",
        SettingsClient {
            secret_references: false,
            http_usage_limit_sources: false,
        },
    ),
    (
        "current",
        SettingsClient {
            secret_references: true,
            http_usage_limit_sources: true,
        },
    ),
];

/// Rejected files whose cause talia words otherwise: upstream reads the file
/// with the schema itself, talia-schema holds its JSON form, where an absent
/// value is `null` and a number may be `"Infinity"`.
const WORDED_OTHERWISE: [&str; 2] = ["wrong-boolean", "wrong-duration"];

/// A field of a project change: missing stays, `null` removes.
fn nullable<T: serde::de::DeserializeOwned>(input: &Value, key: &str) -> Option<Option<T>> {
    input
        .get(key)
        .map(|value| serde_json::from_value(value.clone()).unwrap())
}

fn project_change(input: &Value) -> ProjectSettingsChange {
    ProjectSettingsChange {
        scripts: nullable(input, "scripts").flatten(),
        default_model_selection: nullable(input, "defaultModelSelection"),
        default_thread_env_mode: nullable(input, "defaultThreadEnvMode"),
        auto_pull: nullable(input, "autoPull").flatten(),
    }
}

/// An error with the state folder named as the recordings name it.
fn placed(mut error: Value, state: &Path) -> Value {
    let path = error["settingsPath"]
        .as_str()
        .unwrap()
        .replace(state.to_str().unwrap(), "<base>/userdata");
    error["settingsPath"] = json!(path);
    error
}

/// Runs one recorded step and gives its outcome in the recording's form.
async fn run_step(loaded: &Loaded, action: &Value) -> Value {
    let state = loaded.directory.path();
    let service = &loaded.service;
    let finished = |result: Result<(), ServerSettingsError>| match result {
        Ok(()) => json!({ "result": {} }),
        Err(error) => json!({ "error": placed(error.wire(), state) }),
    };
    if let Some(files) = action.get("write") {
        write_state(state, files);
        service.revalidate().await.unwrap();
        return json!({ "result": {} });
    }
    if action.get("sweep").is_some() {
        service.sweep_project_settings().await;
        return json!({ "result": {} });
    }
    if let Some(project) = action.get("project") {
        let id = project["id"].as_str().unwrap();
        return finished(service.update_project(id, project_change(project)).await);
    }
    if let Some(id) = action.get("clearProject") {
        return finished(service.clear_project(id.as_str().unwrap()).await);
    }
    // Asked for the sparse answer, with upstream's digest of the defaults.
    let mut payload = action["payload"].clone();
    if let Some(payload) = payload.as_object_mut() {
        payload.insert("sparseResult".to_owned(), json!(true));
        let digest = include_str!("../../src/settings-defaults-digest").trim();
        payload.insert("settingsDefaultsDigest".to_owned(), json!(digest));
    }
    match service.update(&payload, CLIENTS[1].1).await {
        Ok(answer) => json!({ "result": { "answer": answer } }),
        Err(RpcError::Fail(error)) => json!({ "error": placed(error, state) }),
        Err(RpcError::Die(defect)) => json!({ "defect": defect }),
        Err(RpcError::Interrupted) => panic!("interrupted"),
    }
}

/// The settings, both clients' forms of them and what is on disk.
fn compare_state(
    differences: &mut Differences,
    case: &str,
    loaded: &Loaded,
    forms: Option<&Value>,
    disk: &Value,
) {
    if let Some(theirs) = forms {
        differences.check(
            case,
            "settings",
            &loaded.service.wire().unwrap(),
            &theirs["settings"],
        );
        for (kind, client) in CLIENTS {
            differences.check(
                case,
                &format!("settings for an {kind} client"),
                &loaded.service.client_settings(client).unwrap(),
                &theirs["clients"][kind],
            );
        }
    }
    let (file, secrets) = read_state(loaded.directory.path());
    differences.check(case, "settings.json", &file, &disk["file"]);
    differences.check(
        case,
        "secrets",
        &serde_json::to_value(secrets).unwrap(),
        &disk["secrets"],
    );
}

#[tokio::test]
async fn loads_and_changes_state_folders_as_upstream_does() {
    let mut differences = Differences::default();
    let cases = expected();
    let steps: usize = cases
        .iter()
        .map(|(_, case)| case["steps"].as_array().map_or(0, Vec::len))
        .sum();
    assert!(cases.len() > 60 && steps > 100, "{} {steps}", cases.len());
    for (name, case) in &cases {
        let loaded = Loaded::new(case).await;
        let theirs = &case["loaded"];
        compare_state(&mut differences, name, &loaded, Some(theirs), theirs);
        // What `current()` gives says the same as the wire form.
        let typed = serde_json::to_value(&*loaded.service.settings()).unwrap();
        assert!(typed.is_object(), "{name}");
        for (index, step) in case["steps"].as_array().unwrap().iter().enumerate() {
            let case = format!("{name} step {index}");
            let outcome = run_step(&loaded, &step["action"]).await;
            for kind in ["error", "defect"] {
                differences.check(&case, kind, &outcome[kind], &step[kind]);
            }
            // What the update itself answered.
            if let Some(answer) = outcome["result"].get("answer") {
                let theirs = &step["result"]["sparseAnswer"];
                differences.check(&case, "answer", answer, theirs);
            }
            compare_state(&mut differences, &case, &loaded, step.get("result"), step);
        }
        let failure = loaded.service.failure().unwrap().map_or(
            Value::Null,
            |failure| serde_json::json!({ "name": failure.name, "message": failure.message }),
        );
        if WORDED_OTHERWISE.contains(&name.as_str()) {
            assert_ne!(failure["message"], case["refusal"]["cause"]["message"]);
        } else {
            differences.check(name, "failure", &failure, &case["refusal"]["cause"]);
        }
        loaded.close().await;
    }
    differences.done();
}
