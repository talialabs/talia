//! `onSessionInit`: the provider list is told of the folder a session has
//! started in, so that it reads it again. `session-init.mjs` records when
//! upstream's adapter does.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use talia_claude_cli::fake::{Script, Step};
use talia_kernel::{ProviderSnapshot, ProviderSnapshots};
use talia_model::ProviderInstanceId;

use crate::session::{Scripts, Session, Setup};

/// The folders it was told to read again.
#[derive(Default)]
struct Told(Mutex<Vec<(String, String)>>);

#[async_trait::async_trait]
impl ProviderSnapshots for Told {
    fn current(&self) -> Vec<ProviderSnapshot> {
        Vec::new()
    }
    async fn refresh(&self, _instance: &ProviderInstanceId) -> Vec<ProviderSnapshot> {
        Vec::new()
    }
    fn rescan_instance_workspace(&self, instance: &ProviderInstanceId, cwd: &str) {
        let mut told = self.0.lock().unwrap();
        told.push((instance.to_string(), cwd.to_owned()));
    }
}

fn script(case: &Value, prompts: u64) -> Script {
    let mut script = Script::new().initialize();
    for _ in 0..prompts {
        script = script.expect_user();
        for kind in case["messages"].as_array().unwrap() {
            script = script.send(match kind.as_str().unwrap() {
                "system" => json!({"type": "system", "subtype": "init", "uuid": "i"}),
                _ => json!({"type": "result", "subtype": "success", "is_error": false,
                    "uuid": "r", "result": ""}),
            });
        }
    }
    if case["ends"] == true {
        script = script.step(Step::Exit(0));
    }
    script
}

#[tokio::test]
async fn the_folder_of_a_session_that_starts_is_read_again_where_upstream_does() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../fixtures/session-init.json")).unwrap();
    for case in cases {
        let temp = tempfile::tempdir().unwrap();
        let told = Arc::new(Told::default());
        let mut setup = Setup {
            snapshots: Some(told.clone()),
            ..Setup::default()
        };
        if let Some(cwd) = case["policy"].get("cwd") {
            setup.policy["cwd"] = cwd.clone();
        }
        let scripts = Scripts::default();
        for prompts in case["processes"].as_array().unwrap() {
            scripts.push(script(&case, prompts.as_u64().unwrap()));
        }
        let mut session = Session::open(temp.path(), setup, scripts).await;
        for (turn, reported) in
            (case["turns"].as_array().unwrap().iter()).zip(case["reported"].as_array().unwrap())
        {
            session
                .start(&json!({"text": "Hello", "policy": turn}))
                .await;
            session.terminal().await;
            if case["ends"] == true {
                // Nothing says that the process is gone; its pipes are in memory.
                for _ in 0..100 {
                    tokio::task::yield_now().await;
                }
            }
            let expected: Vec<(String, String)> = reported
                .as_array()
                .unwrap()
                .iter()
                .map(|name| {
                    let folder = temp.path().join(name.as_str().unwrap());
                    ("claudeAgent".to_owned(), folder.display().to_string())
                })
                .collect();
            assert_eq!(*told.0.lock().unwrap(), expected, "{}", case["name"]);
        }
        assert_eq!(
            session.scripts.played.commands().len(),
            case["processes"].as_array().unwrap().len(),
            "{}",
            case["name"]
        );
        session.runtime.close().await;
    }
}
