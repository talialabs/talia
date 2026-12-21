//! The settings a client gets (`redactServerSettingsForClient`,
//! `serverSettings.ts:182-259`): no saved secret leaves the server.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::slots::{Mapped, SECRET_REDACTED, is_secret_reference, map_secret_values, map_secrets};
use crate::value::{Object, bool_at, object_mut, set, str_at};

/// What the client said it can read, in the `/ws` address.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SettingsClient {
    /// Secret references; an older client sees a saved secret.
    pub secret_references: bool,
    /// Usage limit sources other than `cliproxy`; an older client rejects all
    /// settings that hold one.
    pub http_usage_limit_sources: bool,
}

impl SettingsClient {
    /// `readSettingsClient` (`ws.ts:1396-1402`).
    #[must_use]
    pub fn from_query(query: &BTreeMap<String, String>) -> Self {
        let capabilities: Vec<&str> = query
            .get("clientCapabilities")
            .map(|value| value.split(',').collect())
            .unwrap_or_default();
        Self {
            secret_references: capabilities.contains(&"settingsSecretReferences"),
            http_usage_limit_sources: capabilities.contains(&"httpUsageLimitSources"),
        }
    }
}

/// The secret provider kinds this server knows the config of.
const SECRET_PROVIDER_KINDS: [&str; 1] = ["one_password"];

/// The settings as `client` may see them.
pub(crate) fn redact(mut settings: Value, client: SettingsClient) -> Value {
    map_secrets(&mut settings, &mut |slot| {
        if slot.sensitive {
            Mapped {
                value: String::new(),
                redacted: slot.redacted || !slot.value.is_empty(),
            }
        } else {
            Mapped {
                value: slot.value,
                redacted: false,
            }
        }
    });
    if !client.secret_references {
        map_secret_values(&mut settings, &mut |value, _| {
            if is_secret_reference(value) {
                json!(SECRET_REDACTED)
            } else {
                value.clone()
            }
        });
    }
    if let Some(observability) = object_mut(&mut settings, "observability") {
        for key in ["otlpTracesUrl", "otlpMetricsUrl", "otlpLogsUrl"] {
            if let Some(url) = observability.get_mut(key)
                && let Some(redacted) = url.as_str().map(redact_url)
            {
                *url = Value::String(redacted);
            }
        }
    }
    // A newer kind's config may hold credentials this build cannot recognize.
    for entry in object_mut(&mut settings, "secretProviders")
        .into_iter()
        .flat_map(Object::values_mut)
    {
        if str_at(entry, "kind").is_none_or(|kind| !SECRET_PROVIDER_KINDS.contains(&kind)) {
            crate::value::remove(entry, "config");
        }
    }
    if !client.http_usage_limit_sources
        && let Some(sources) = object_mut(&mut settings, "usageLimitSources")
    {
        sources.retain(|_, source| str_at(source, "kind") == Some("cliproxy"));
    }
    redact_mcp_servers(&mut settings);
    settings
}

/// A sensitive variable shows only that a value is stored.
fn redact_variable(variable: &mut Value) {
    if bool_at(variable, "sensitive") != Some(true) {
        crate::value::remove(variable, "valueRedacted");
        return;
    }
    let stored = str_at(variable, "value").is_some_and(|value| !value.is_empty())
        || bool_at(variable, "valueRedacted") == Some(true);
    set(variable, "value", json!(""));
    if stored {
        set(variable, "valueRedacted", Value::Bool(true));
    }
}

fn redact_servers(servers: &mut Value) {
    for server in servers
        .as_object_mut()
        .into_iter()
        .flat_map(Object::values_mut)
    {
        let Some(transport) = server.get_mut("transport") else {
            continue;
        };
        for list in ["env", "headers"] {
            if let Some(variables) = transport.get_mut(list).and_then(Value::as_array_mut) {
                variables.iter_mut().for_each(redact_variable);
            }
        }
        // An OAuth client secret is handled as a header is.
        if let Some(secret) = transport
            .get_mut("oauth")
            .and_then(|oauth| oauth.get_mut("clientSecret"))
        {
            redact_variable(secret);
        }
    }
}

/// `redactMcpServerSecrets`, for the environment's servers and each project's.
fn redact_mcp_servers(settings: &mut Value) {
    if let Some(servers) = settings.get_mut("mcpServers") {
        redact_servers(servers);
    }
    for overrides in object_mut(settings, "projectSettingsOverrides")
        .into_iter()
        .flat_map(Object::values_mut)
    {
        if let Some(servers) = overrides.get_mut("mcpServers") {
            redact_servers(servers);
        }
    }
}

/// `URL` userinfo starts after this: a special scheme and any slashes, any
/// scheme with `//`, or `//` alone. Returns the length and whether `\` ends the
/// authority too.
fn authority_start(url: &str) -> Option<(usize, bool)> {
    let slashes = |from: usize| {
        url[from..]
            .find(|c| c != '/' && c != '\\')
            .map_or(url.len(), |length| from + length)
    };
    let lower = url.to_ascii_lowercase();
    for scheme in ["https:", "http:", "ftp:", "wss:", "ws:"] {
        if lower.starts_with(scheme) {
            return Some((slashes(scheme.len()), true));
        }
    }
    if let Some((scheme, _)) = lower.split_once("://")
        && scheme.starts_with(|c: char| c.is_ascii_lowercase())
        && scheme
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "+.-".contains(c))
    {
        return Some((scheme.len() + 3, false));
    }
    let end = slashes(0);
    (end >= 2).then_some((end, true))
}

/// `UrlParams.redactUrl`'s userinfo: found in the URL as a browser would read
/// it, replaced in the URL as it is spelled.
fn redact_userinfo(url: &str) -> String {
    let mut normalized = String::new();
    // Where each byte of `normalized` is in `url`.
    let mut offsets = Vec::new();
    for (at, c) in url.char_indices() {
        if matches!(c, '\t' | '\n' | '\r') || (normalized.is_empty() && c <= ' ') {
            continue;
        }
        normalized.push(c);
        offsets.extend(at..at + c.len_utf8());
    }
    let Some((start, special)) = authority_start(&normalized) else {
        return url.to_owned();
    };
    let rest = &normalized[start..];
    let end = rest
        .find(|c| matches!(c, '/' | '?' | '#') || (special && c == '\\'))
        .unwrap_or(rest.len());
    match rest[..end].rfind('@') {
        Some(at) => format!(
            "{}REDACTED:REDACTED{}",
            &url[..offsets[start]],
            &url[offsets[start + at]..]
        ),
        None => url.to_owned(),
    }
}

/// `redactConfiguredUrl`: userinfo and every query value, since an operator's
/// URL can hold a credential under any name.
pub(crate) fn redact_url(url: &str) -> String {
    let url = if url.contains('@') {
        redact_userinfo(url)
    } else {
        url.to_owned()
    };
    let Some(query) = url.find('?') else {
        return url;
    };
    let hash = url.find('#');
    if hash.is_some_and(|hash| hash < query) {
        return url;
    }
    let end = hash.unwrap_or(url.len());
    let redacted: Vec<String> = url[query + 1..end]
        .split('&')
        .map(|part| match part.split_once('=') {
            Some((key, _)) => format!("{key}=REDACTED"),
            None => part.to_owned(),
        })
        .collect();
    format!("{}{}{}", &url[..=query], redacted.join("&"), &url[end..])
}
