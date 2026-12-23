//! Whose quota an instance spends (`codexRoutesSpendNativeQuota`): a stored
//! login says little when the configuration sends the requests elsewhere.

use serde_json::Value;
use url::Url;

/// `codexRouteBaseUrl`. `Some(None)` is OpenAI's own for the login; `None` a
/// route that cannot be read.
fn base_url(config: &Value) -> Option<Option<&str>> {
    let text = |value: &Value| value.is_null() || value.is_string();
    let providers = &config["model_providers"];
    let reads = config.is_object()
        && text(&config["model_provider"])
        && text(&config["openai_base_url"])
        && match providers {
            Value::Null => config.get("model_providers").is_none(),
            Value::Object(all) => {
                { all.values() }.all(|it| it.is_object() && text(&it["base_url"]))
            }
            _ => false,
        };
    if !reads {
        return None;
    }
    let provider = config["model_provider"].as_str().unwrap_or("openai");
    if provider == "openai" {
        let own = config["openai_base_url"].as_str();
        return Some(own.filter(|url| !url.is_empty()));
    }
    Some(providers.get(provider)?["base_url"].as_str())
}

fn is_native(config: &Value) -> bool {
    match base_url(config) {
        None => false,
        Some(None) => true,
        Some(Some(url)) => Url::parse(url).is_ok_and(|url| {
            url.scheme() == "https"
                && matches!(url.host_str(), Some("api.openai.com" | "chatgpt.com"))
        }),
    }
}

/// `codexCustomEndpoint`: the origin model requests go to, when it is not
/// OpenAI's.
pub(crate) fn custom_endpoint(config: &Value) -> Option<String> {
    let url = base_url(config).flatten().filter(|url| !url.is_empty())?;
    let url = Url::parse(url).ok()?;
    let is_custom = matches!(url.scheme(), "http" | "https") && !is_native(config);
    is_custom.then(|| url.origin().ascii_serialization())
}

/// `account` is the answer to `account/read`.
pub(crate) fn spends_native_quota(account: &Value, config: &Value) -> bool {
    account["requiresOpenaiAuth"] == true
        && account["account"]["type"] != "apiKey"
        && is_native(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// `CodexProvider.test.ts:351`
    #[test]
    fn only_a_login_at_openai_on_a_native_route_spends_its_quota() {
        let hub = json!({
            "model_provider": "hub",
            "model_providers": { "hub": { "base_url": "https://hub.example.com/v1" } },
        });
        let own = |url: &str| json!({ "openai_base_url": url });
        let cases = [
            ("chatgpt", true, json!({}), true),
            ("chatgpt", true, own("https://chatgpt.com/x"), true),
            ("chatgpt", true, own("https://proxy.example.com"), false),
            ("chatgpt", true, hub.clone(), false),
            (
                "chatgpt",
                true,
                json!({ "model_provider": "missing" }),
                false,
            ),
            ("chatgpt", true, Value::Null, false),
            ("chatgpt", false, json!({}), false),
            ("apiKey", true, json!({}), false),
        ];
        for (kind, requires, config, expected) in cases {
            let account = json!({ "account": { "type": kind }, "requiresOpenaiAuth": requires });
            let spends = spends_native_quota(&account, &config);
            assert_eq!(spends, expected, "{kind} {requires} {config}");
        }
        let endpoints = [
            (hub, Some("https://hub.example.com")),
            (
                own("http://127.0.0.1:8317/v1"),
                Some("http://127.0.0.1:8317"),
            ),
            (own("https://chatgpt.com/x"), None),
            (json!({}), None),
        ];
        for (config, expected) in endpoints {
            assert_eq!(custom_endpoint(&config).as_deref(), expected, "{config}");
        }
    }
}
