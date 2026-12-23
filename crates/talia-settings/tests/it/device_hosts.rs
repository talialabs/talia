//! `server.updateSettings` asks which of the SSH hosts a client saves are
//! another machine, and saves those (`ws.ts`).

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Feature, Registry, RpcRequest, ServerOptions, assemble};
use talia_kernel::DeviceHostFilter;
use talia_settings::Settings;

struct NotMe;

#[async_trait]
impl DeviceHostFilter for NotMe {
    async fn remote_hosts(&self, hosts: Vec<Value>) -> Vec<Value> {
        hosts
            .into_iter()
            .filter(|host| host["target"] != "me")
            .collect()
    }
}

struct Around(Arc<ServerOptions>);

impl Feature for Around {
    fn name(&self) -> &'static str {
        "around"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<ServerOptions>(self.0.clone());
        app.provides::<dyn DeviceHostFilter>(Arc::new(NotMe));
    }
}

#[tokio::test]
async fn a_saved_host_that_is_this_machine_is_not_kept() {
    let state = tempfile::tempdir().unwrap();
    let around = Around(Arc::new(ServerOptions {
        host: None,
        port: 0,
        base_dir: state.path().to_owned(),
        state_dir: state.path().to_owned(),
        cwd: state.path().to_owned(),
        static_dir: None,
        no_browser: true,
        auto_bootstrap_project_from_cwd: false,
    }));
    let app = assemble(&[&around, &Settings]).unwrap();
    let host = |id: &str| json!({ "kind": "ssh", "id": id, "label": id, "target": id });
    let patch = json!({ "patch": { "deviceHosts": [host("me"), host("far")] } });
    let answer = app
        .rpc
        .call(RpcRequest::local("server.updateSettings", patch))
        .await
        .unwrap();
    let saved: Vec<&Value> = answer["deviceHosts"].as_array().unwrap().iter().collect();
    assert_eq!(saved.len(), 1, "{answer}");
    assert_eq!(saved[0]["target"], "far");
    let file = std::fs::read_to_string(state.path().join("settings.json")).unwrap();
    assert!(!file.contains("\"me\""), "{file}");
}
