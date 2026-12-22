//! A generator asked for a text the server writes, such as a title or a commit
//! message (`TextGenerators.runner`, and `decodeJsonReply` of
//! `textGenerationOperations.ts`).

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use talia_app::{Need, Want};
use talia_contracts::TextGeneratorConfig;
use talia_kernel::{Env, ModelApis, SecretReader, SettingsReader, TextQuestion};
use talia_prims::timeout;

use super::{GENERATE_TIMEOUT, connection, label_of};

pub(crate) struct Writing {
    pub(crate) env: Need<Env>,
    pub(crate) settings: Need<dyn SettingsReader>,
    pub(crate) secrets: Want<dyn SecretReader>,
}

/// Whether the reply holds what `schema` asks for. A required string must be
/// there; what upstream fills in when it is missing (`needsRefinement` of a
/// title) is only checked when given.
fn fits(schema: &str, answer: &Value) -> bool {
    let Ok(schema) = serde_json::from_str::<Value>(schema) else {
        return false;
    };
    let (Some(properties), Some(answer)) = (schema["properties"].as_object(), answer.as_object())
    else {
        return false;
    };
    let required = |name: &str| {
        let all = schema["required"].as_array();
        all.is_some_and(|all| all.iter().any(|it| it == name))
    };
    properties.iter().all(|(name, property)| {
        let kind = property["type"].as_str();
        match answer.get(name) {
            Some(value) if kind == Some("string") => value.is_string(),
            Some(value) if kind == Some("boolean") => value.is_boolean(),
            Some(_) => true,
            None => kind != Some("string") || !required(name),
        }
    })
}

impl Writing {
    async fn write(
        &self,
        config: &TextGeneratorConfig,
        question: &TextQuestion,
    ) -> Result<Value, String> {
        if !config.enabled {
            let label = label_of(config);
            return Err(format!(
                "{label} is off. Turn it on in Settings → Providers."
            ));
        }
        let connection = connection(config, self.secrets.get().map(Arc::as_ref)).await?;
        let label = &connection.label;
        let clock = Arc::clone(&self.env.get().clock);
        let model = question.selection.model.as_str();
        let asked = connection.generate(model, &question.prompt);
        let text = timeout(clock.as_ref(), GENERATE_TIMEOUT, asked)
            .await
            .ok_or_else(|| format!("{label} took too long to respond."))??;
        serde_json::from_str::<Value>(talia_json::first_object(&text))
            .ok()
            .filter(|answer| fits(question.schema, answer))
            .ok_or_else(|| format!("{label} returned invalid structured output."))
    }
}

#[async_trait]
impl ModelApis for Writing {
    async fn ask(&self, question: &TextQuestion) -> Option<Result<Value, String>> {
        let settings = self.settings.get().current();
        let config = settings
            .text_generators
            .get(&question.selection.instance_id)?;
        Some(self.write(config, question).await)
    }
}
