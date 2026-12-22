//! A session that is opened only to learn what the account offers: by a check
//! that knows nothing yet, and at the end of a sign-in.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};
use talia_acp::error::{AcpError, METHOD_NOT_FOUND};
use talia_acp::flavor::Rewrite;
use talia_acp::js::Object;
use talia_acp::runtime::{Launch, Listener, Runtime, choices};
use talia_acp::wire::Later;
use talia_claude_cli::Command;

use crate::catalog::Catalog;
use crate::flavor::{client_info, sign_in_method};
use crate::launch::Instance;
use crate::normalize::Reports;

/// Hears the commands the agent has.
pub struct Look(Mutex<Reports>);

impl Look {
    #[must_use]
    pub fn new(catalog: Arc<Catalog>) -> Arc<Self> {
        Arc::new(Self(Mutex::new(Reports::new(catalog))))
    }
}

impl Listener for Look {
    fn sign_in_method(&self, configured: &str, initialized: &Value) -> String {
        sign_in_method(configured, initialized)
    }

    fn update(&self, _runtime: &Arc<Runtime>, mut params: Object) -> Option<Later> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .update(&mut params);
        None
    }

    fn request(&self, runtime: &Arc<Runtime>, id: Value, method: &str, _params: Object) {
        let text = format!("Method not found: {method}");
        runtime.respond(id, Err(AcpError::request(METHOD_NOT_FOUND, text)));
    }

    fn closed(&self, _runtime: &Arc<Runtime>, _error: &AcpError) {}
}

/// How `command` is started in `cwd` for a session without tools.
#[must_use]
pub fn launch(
    instance: &Instance,
    command: Command,
    cwd: &Path,
    authenticate_eagerly: bool,
) -> Launch {
    Launch {
        command,
        client_info: client_info(),
        client_capabilities: json!({
            "fs": {"readTextFile": false, "writeTextFile": false},
            "terminal": false,
            "session": {"notices": {}, "compaction": {}},
        }),
        auth_method: Some(instance.auth_method.clone()),
        authenticate_eagerly,
        prefer_resume: true,
        cwd: cwd.display().to_string(),
        mcp_servers: Vec::new(),
        additional_directories: Vec::new(),
    }
}

/// Learns from the open session of `runtime`.
pub async fn learn(runtime: &Runtime, catalog: &Catalog) {
    let options = runtime.config_options();
    catalog.learn(&options, &runtime.modes(), hears(runtime), true);
    // The agent says only of the selected model how it can think.
    let model = options
        .iter()
        .find(|option| option["id"] == "model")
        .cloned();
    let model = model.unwrap_or_default();
    let current = model["currentValue"].as_str().unwrap_or("");
    for choice in choices(&model) {
        let Some(slug) = choice["value"].as_str().filter(|slug| *slug != current) else {
            continue;
        };
        if runtime
            .set_config_option("model", &json!(slug))
            .await
            .is_ok()
        {
            catalog.learn_levels(slug, &runtime.config_options());
        }
    }
    if !current.is_empty() {
        // Some releases remember the last choice for the next session.
        let _ = runtime.set_config_option("model", &json!(current)).await;
    }
}

/// Whether prompts may hold recordings.
pub fn hears(runtime: &Runtime) -> bool {
    runtime.initialized()["agentCapabilities"]["promptCapabilities"]["audio"] == true
}
