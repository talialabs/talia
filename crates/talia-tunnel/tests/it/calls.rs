//! What the app hears about `cloudflared`, decoded with the app's own types.

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::{App, Feature, Registry, RpcError, RpcRequest, ServerOptions};
use talia_contracts_rpc::{RelayClientInstallFailedError, RelayClientInstallProgressEventSchema};
use talia_kernel::Env;
use talia_prims::{ManualClock, SeededRandom, SystemClock, Uuids};
use talia_tunnel::{OVERRIDE, TunnelFeature};

struct Services(ServerOptions);

impl Feature for Services {
    fn name(&self) -> &'static str {
        "services"
    }

    fn register(&self, app: &mut Registry) {
        let random = Arc::new(SeededRandom::from_number(1));
        app.provides(Arc::new(Env {
            uuids: Arc::new(Uuids::new(random, Arc::new(ManualClock::at(0)))),
            clock: Arc::new(SystemClock::new()),
        }));
        app.provides(Arc::new(self.0.clone()));
    }
}

/// The feature where the user's variable names `program`.
fn app(folder: &Path, program: &Path) -> App {
    let services = Services(ServerOptions {
        host: None,
        port: 0,
        base_dir: folder.to_owned(),
        state_dir: folder.join("userdata"),
        cwd: folder.to_owned(),
        static_dir: None,
        no_browser: true,
        auto_bootstrap_project_from_cwd: false,
    });
    let program = program.display().to_string();
    let variables = move |name: &str| (name == OVERRIDE).then(|| program.clone());
    let tunnel = TunnelFeature::closed().reading(Arc::new(variables));
    talia_app::assemble(&[&services, &tunnel]).unwrap()
}

async fn status(app: &App) -> Value {
    let request = RpcRequest::local("cloud.getRelayClientStatus", json!({}));
    app.rpc.call(request).await.unwrap()
}

async fn install(app: &App) -> (Vec<Value>, Result<(), RpcError>) {
    let mut heard = Vec::new();
    let request = RpcRequest::local("cloud.installRelayClient", json!({}));
    let ended = app.rpc.stream(request, &mut heard).await;
    (heard, ended)
}

#[tokio::test]
async fn the_app_hears_which_program_there_is_and_how_far_its_installation_is() {
    let folder = tempfile::tempdir().unwrap();
    let program = folder.path().join("cloudflared");
    let write = |version: &str| {
        let script = format!("#!/bin/sh\necho 'cloudflared version {version} (built today)'\n");
        std::fs::write(&program, script).unwrap();
        let mode = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(&program, mode).unwrap();
    };

    write("2026.11.0");
    let there = app(folder.path(), &program);
    let available = json!({
        "status": "available", "executablePath": program, "source": "override",
        "version": "2026.11.0",
    });
    assert_eq!(status(&there).await, available);
    let (heard, ended) = install(&there).await;
    ended.unwrap();
    let expected = [
        json!({ "type": "progress", "stage": "checking" }),
        json!({ "type": "complete", "status": available }),
    ];
    assert_eq!(heard, expected);
    for event in heard {
        serde_json::from_value::<RelayClientInstallProgressEventSchema>(event).unwrap();
    }

    write("2024.1.0");
    let old = app(folder.path(), &program);
    let missing = json!({ "status": "missing", "version": "2026.12.2" });
    assert_eq!(status(&old).await, missing);
    let (heard, ended) = install(&old).await;
    assert_eq!(heard.len(), 1);
    let Err(RpcError::Fail(error)) = ended else {
        panic!("{ended:?}");
    };
    assert_eq!(error["reason"], "override_missing");
    serde_json::from_value::<RelayClientInstallFailedError>(error).unwrap();
}
