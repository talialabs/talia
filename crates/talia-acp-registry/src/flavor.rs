//! An agent a person added, as an ACP agent (`makeAcpRegistryAdapter`).

use std::path::Path;
use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use serde_json::json;
use talia_acp::error::{AcpError, INVALID_PARAMS};
use talia_acp::flavor::{Flavor, Start};
use talia_acp::runtime::{Runtime, model_option, offers};
use talia_model::*;
use talia_provider::{OpenSession, RuntimePolicy};

use crate::launch::{self, client_capabilities, client_info};
use crate::settings::Instance;
use crate::snapshot::custom_slugs;

pub const DRIVER: &str = "acpRegistry";
const UNKNOWN_MODEL: &str = "The requested model is not available in this session.";

/// `AcpProviderCapabilities`
pub fn capabilities() -> &'static ProviderCapabilities {
    static CAPABILITIES: OnceLock<ProviderCapabilities> = OnceLock::new();
    CAPABILITIES.get_or_init(|| {
        serde_json::from_str(include_str!("../data/capabilities.json"))
            .expect("the embedded capabilities are generated and tested")
    })
}

pub struct Registry {
    pub instance: Arc<Instance>,
}

#[async_trait]
impl Flavor for Registry {
    fn driver(&self) -> &'static str {
        DRIVER
    }

    /// Upstream names the driver where it has no name of the agent's own.
    fn harness(&self) -> &'static str {
        DRIVER
    }

    fn capabilities(&self) -> ProviderCapabilities {
        capabilities().clone()
    }

    async fn start(&self, session: &OpenSession, cwd: &str) -> Result<Start, AcpError> {
        let environment = &session.runtime_policy.environment;
        let extra: Vec<(String, String)> = environment
            .iter()
            .map(|(name, value)| (name.clone(), value.reveal().to_owned()))
            .collect();
        let (instance, folder) = (Arc::clone(&self.instance), cwd.to_owned());
        let command = tokio::task::spawn_blocking(move || {
            launch::command(&instance, Path::new(&folder), &extra)
        });
        let command = command
            .await
            .map_err(|error| error.to_string())
            .and_then(|command| command.map_err(str::to_owned))
            .map_err(|detail| AcpError::Spawn {
                command: self.instance.command_path.clone(),
                detail,
            })?;
        let method = &self.instance.auth_method_id;
        Ok(Start {
            command,
            auth_method: (!method.is_empty()).then(|| method.clone()),
            authenticate_eagerly: false,
            client_info: client_info(),
            client_capabilities: client_capabilities(),
        })
    }

    /// The model is a choice of the session's model option, or of the models
    /// that `session/new` listed beside its options.
    async fn select_model(
        &self,
        runtime: &Runtime,
        selection: &ModelSelection,
    ) -> Result<(), AcpError> {
        let model = selection.model.as_str();
        if model.is_empty() {
            return Ok(());
        }
        let custom = custom_slugs(&self.instance.custom_models)
            .iter()
            .any(|slug| slug == model);
        let options = runtime.config_options();
        let option = model_option(&options);
        let listed = runtime.models();
        if let Some(option) = option {
            let id = option["id"].as_str().unwrap_or("model");
            if offers(option, model) {
                return runtime.set_config_option(id, &json!(model)).await;
            }
            if custom {
                // The agent is asked, although it does not list the model.
                let params =
                    json!({"sessionId": runtime.session(), "configId": id, "value": model});
                let asked = runtime.request("session/set_config_option", params);
                return asked.await.map(|_| ());
            }
        } else if let Some(models) = &listed {
            let offered = models["availableModels"].as_array().into_iter().flatten();
            if custom || offered.into_iter().any(|it| it["modelId"] == model) {
                return runtime.set_model(model).await;
            }
        }
        let unlisted = option.is_some() || listed.is_some();
        if unlisted && !custom && !matches!(model, "default" | "auto") {
            return Err(AcpError::request(INVALID_PARAMS, UNKNOWN_MODEL));
        }
        Ok(())
    }

    /// A mode picked beside the model is the user's own choice, unless the
    /// thread is held below full access.
    fn mode_choices_allowed(&self, policy: &RuntimePolicy) -> bool {
        policy
            .max_runtime_mode
            .is_none_or(|ceiling| ceiling == RuntimeMode::FullAccess)
    }

    /// Claude finds tools on demand by itself.
    fn tool_exposure(&self) -> Option<&'static str> {
        let claude = self.instance.is_agent("claude-acp", &["claude-agent-acp"]);
        (!claude).then_some("deferred-proxy")
    }

    fn failure(&self, error: &AcpError) -> Option<String> {
        match error {
            AcpError::Spawn { detail, .. } => Some(detail.clone()),
            _ => None,
        }
    }
}
