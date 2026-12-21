//! The control protocol's requests and typed answers.

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::options::{Options, SystemPrompt};

/// The response to `initialize`.
#[derive(Debug, Clone, PartialEq)]
pub struct InitializeResponse {
    pub raw: Value,
}

impl InitializeResponse {
    fn list(&self, key: &str) -> &[Value] {
        self.raw
            .get(key)
            .and_then(Value::as_array)
            .map_or(&[], Vec::as_slice)
    }

    /// Slash commands: `{name, description, argumentHint, aliases?}`.
    pub fn commands(&self) -> &[Value] {
        self.list("commands")
    }

    pub fn agents(&self) -> &[Value] {
        self.list("agents")
    }

    /// Models: `{value, displayName, description, …}`.
    pub fn models(&self) -> &[Value] {
        self.list("models")
    }

    /// `{email, organization, subscriptionType, tokenSource, apiKeySource,
    /// apiProvider}`, each optional.
    pub fn account(&self) -> Option<&Value> {
        self.raw.get("account")
    }

    pub fn output_style(&self) -> Option<&str> {
        self.raw.get("output_style").and_then(Value::as_str)
    }
}

/// What an interrupt left behind, by message uuid.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct InterruptReceipt {
    #[serde(default)]
    pub still_queued: Vec<String>,
    #[serde(default)]
    pub cancelled: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct McpSetServers {
    #[serde(default)]
    pub added: Vec<String>,
    #[serde(default)]
    pub removed: Vec<String>,
    #[serde(default)]
    pub errors: Map<String, Value>,
}

fn strings(values: &[String]) -> Value {
    Value::Array(values.iter().cloned().map(Value::String).collect())
}

/// Builds the `initialize` request, keys in the SDK's order. `hooks` is the
/// registration payload and `manifests` the captured in-process MCP servers.
pub(crate) fn initialize_request(
    options: &Options,
    hooks: Option<Value>,
    manifests: Option<Value>,
) -> Value {
    let mut request = Map::new();
    let mut put = |key: &str, value: Option<Value>| {
        if let Some(value) = value {
            request.insert(key.to_owned(), value);
        }
    };
    put("subtype", Some("initialize".into()));
    put("hooks", hooks);
    let servers: Vec<String> = options
        .sdk_mcp_servers
        .iter()
        .map(|(name, _)| name.clone())
        .collect();
    put(
        "sdkMcpServers",
        (!servers.is_empty()).then(|| strings(&servers)),
    );
    put("sdkMcpServerManifests", manifests);
    put("jsonSchema", options.json_schema.clone());
    let (system_prompt, append, exclude) = match &options.system_prompt {
        SystemPrompt::Unset => (Some(strings(&[String::new()])), None, None),
        SystemPrompt::Text(text) => (Some(strings(std::slice::from_ref(text))), None, None),
        SystemPrompt::Preset {
            append,
            exclude_dynamic_sections,
        } => (None, append.clone(), *exclude_dynamic_sections),
    };
    put("systemPrompt", system_prompt);
    put("appendSystemPrompt", append.map(Value::String));
    put("excludeDynamicSections", exclude.map(Value::Bool));
    put("agents", options.agents.clone());
    put("title", options.title.clone().map(Value::String));
    put(
        "promptSuggestions",
        options.prompt_suggestions.map(Value::Bool),
    );
    put(
        "supportedDialogKinds",
        options.supported_dialog_kinds.as_deref().map(strings),
    );
    Value::Object(request)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unset_system_prompt_is_one_empty_string() {
        let request = initialize_request(&Options::new("claude"), None, None);
        assert_eq!(
            talia_json::stringify(&request),
            r#"{"subtype":"initialize","systemPrompt":[""]}"#
        );
    }
}
