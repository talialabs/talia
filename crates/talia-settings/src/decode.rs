//! `decodeSettingsFile` (`serverSettings.ts:698-735`): a settings file as the
//! server reads it.

use serde_json::{Value, json};

use crate::schema::{self, Failed};
use crate::value::{Object, object_mut, set, str_at};

/// Why a settings file was rejected. The text is what upstream's cause says;
/// writes are refused with it until the file is repaired.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileFailure {
    /// The class of upstream's error, `SchemaError`.
    pub name: String,
    pub message: String,
}

pub(crate) struct DecodedFile {
    /// The settings, or the defaults with opt-in behaviour off.
    pub settings: Value,
    /// `providers`, `bitbucket` and `github` of older files.
    pub legacy: Option<Value>,
    pub failure: Option<FileFailure>,
}

/// An MCP server written the way other agents' configs write one, read as
/// upstream's shape (`serverSettings.ts:607-645`).
fn read_mcp_server_snippet(entry: &Value) -> Value {
    let Some(source) = entry.as_object() else {
        return entry.clone();
    };
    if source.contains_key("transport") {
        return entry.clone();
    }
    let variables = |values: Option<&Value>, sensitive: bool| {
        values.map(|values| match values.as_object() {
            Some(entries) => Value::Array(
                entries
                    .iter()
                    .map(|(name, value)| {
                        let mut variable = json!({ "name": name, "value": value });
                        if sensitive {
                            set(&mut variable, "sensitive", Value::Bool(true));
                        }
                        variable
                    })
                    .collect(),
            ),
            None => values.clone(),
        })
    };
    let mut server = Object::new();
    if let Some(enabled) = source.get("enabled") {
        server.insert("enabled".to_owned(), enabled.clone());
    } else if source.get("disabled") == Some(&Value::Bool(true)) {
        server.insert("enabled".to_owned(), Value::Bool(false));
    }
    let mut transport = Object::new();
    let mut insert = |key: &str, value: Option<Value>| {
        if let Some(value) = value {
            transport.insert(key.to_owned(), value);
        }
    };
    if let Some(command) = source.get("command").filter(|v| v.is_string()) {
        insert("type", Some(json!("stdio")));
        insert("command", Some(command.clone()));
        insert("args", source.get("args").cloned());
        insert("env", variables(source.get("env"), false));
    } else {
        // Google's docs and some editors write `serverUrl`.
        let url = source
            .get("url")
            .filter(|v| v.is_string())
            .or_else(|| source.get("serverUrl").filter(|v| v.is_string()));
        let Some(url) = url else {
            return entry.clone();
        };
        insert("type", Some(json!("http")));
        insert("url", Some(url.clone()));
        insert("headers", variables(source.get("headers"), true));
        let oauth = source.get("oauth").map(|oauth| {
            let mut oauth = oauth.clone();
            if let Some(secret) = str_at(&oauth, "clientSecret").map(str::to_owned) {
                set(
                    &mut oauth,
                    "clientSecret",
                    json!({ "value": secret, "sensitive": true }),
                );
            }
            oauth
        });
        insert("oauth", oauth);
    }
    server.insert("transport".to_owned(), Value::Object(transport));
    Value::Object(server)
}

fn read_mcp_server_snippets(file: &mut Value) {
    fn servers(value: &mut Value) {
        if let Some(servers) = value.as_object_mut() {
            for server in servers.values_mut() {
                *server = read_mcp_server_snippet(server);
            }
        }
    }
    if let Some(value) = file.get_mut("mcpServers") {
        servers(value);
    }
    if let Some(projects) = object_mut(file, "projectSettingsOverrides") {
        for overrides in projects.values_mut() {
            if let Some(value) = overrides.get_mut("mcpServers") {
                servers(value);
            }
        }
    }
}

/// Drivers read `config.binaryPath` only, so one written beside `driver` moves
/// into `config` (`serverSettings.ts:676-692`).
fn read_instance_binary_paths(file: &mut Value) {
    let Some(instances) = object_mut(file, "providerInstances") else {
        return;
    };
    for instance in instances.values_mut() {
        let Some(path) = str_at(instance, "binaryPath").map(str::to_owned) else {
            continue;
        };
        let config = instance.get("config").filter(|config| !config.is_null());
        let mut config = match config {
            None => Object::new(),
            Some(Value::Object(config)) if !config.contains_key("binaryPath") => config.clone(),
            Some(_) => continue,
        };
        config.insert("binaryPath".to_owned(), Value::String(path));
        crate::value::remove(instance, "binaryPath");
        set(instance, "config", Value::Object(config));
    }
}

/// Retired token delivery is read as `paragraph` (`serverSettings.ts:532-543`).
fn read_retired_streaming_mode(file: &mut Value) {
    fn retire(value: &mut Value) {
        if str_at(value, "responseStreamingMode") == Some("token") {
            set(value, "responseStreamingMode", json!("paragraph"));
        }
    }
    retire(file);
    if let Some(projects) = object_mut(file, "projectSettingsOverrides") {
        projects.values_mut().for_each(retire);
    }
}

/// The settings of older files that now live elsewhere.
fn decode_legacy(file: &Value) -> Result<Value, FileFailure> {
    // The message is the schema's: each of the three is a record.
    let schema_failure = |message: String| FileFailure {
        name: "SchemaError".to_owned(),
        message,
    };
    let Some(file) = file.as_object() else {
        return Err(schema_failure("Expected object".to_owned()));
    };
    let mut legacy = Object::new();
    for key in ["providers", "bitbucket", "github"] {
        match file.get(key) {
            None => {}
            Some(value) if value.is_object() => {
                legacy.insert(key.to_owned(), value.clone());
            }
            Some(_) => {
                return Err(schema_failure(format!("Expected object\n  at [\"{key}\"]")));
            }
        }
    }
    Ok(Value::Object(legacy))
}

fn syntax_failure(message: String) -> FileFailure {
    FileFailure {
        name: "SchemaError".to_owned(),
        message,
    }
}

/// The file may hold choices that can no longer be read, so opt-in behaviour
/// stays off (`serverSettings.ts:716-731`).
fn untrusted_defaults(mut defaults: Value) -> Value {
    for (key, value) in [
        ("continueThreadsAfterServerUpdate", json!(false)),
        ("usageHistoryRetentionDays", json!("unlimited")),
        ("requireConnectDeviceApproval", json!(true)),
        ("enablePreviewTunnel", json!(false)),
        ("enableAgentBrowserAccess", json!(false)),
        ("defaultRuntimeMode", json!("approval-required")),
        ("sidebarAutoSettleAfterDays", Value::Null),
        ("sidebarAutoSettleOnMerge", json!(false)),
        ("promptSuggestionsEnabled", json!(false)),
    ] {
        set(&mut defaults, key, value);
    }
    defaults
}

pub(crate) fn decode_settings_file(raw: &str) -> Result<DecodedFile, Failed> {
    let (decoded, legacy) = match talia_json::parse_lenient(raw) {
        Err(error) => {
            let failure = syntax_failure(error.to_string());
            (Err(failure.clone()), Err(failure))
        }
        Ok(parsed) => {
            let legacy = decode_legacy(&parsed);
            let mut file = parsed;
            read_mcp_server_snippets(&mut file);
            read_instance_binary_paths(&mut file);
            read_retired_streaming_mode(&mut file);
            let decoded = match schema::decode("ServerSettings", &file) {
                Ok(settings) => Ok(settings),
                Err(Failed::Schema(error)) => Err(syntax_failure(error.to_string())),
                Err(error @ Failed::Missing(_)) => return Err(error),
            };
            (decoded, legacy)
        }
    };
    let (legacy, legacy_failure) = match legacy {
        Ok(legacy) => (Some(legacy), None),
        Err(failure) => (None, Some(failure)),
    };
    let (settings, failure) = match (decoded, legacy_failure) {
        (Ok(settings), None) => (settings, None),
        (Ok(_), Some(failure)) | (Err(failure), _) => (
            untrusted_defaults(schema::default_settings()?),
            Some(failure),
        ),
    };
    Ok(DecodedFile {
        settings,
        legacy,
        failure,
    })
}
