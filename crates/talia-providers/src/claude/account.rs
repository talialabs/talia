//! Whether the account the CLI reports is signed in, and what to call it.

use serde_json::{Value, json};
use talia_prims::js;

use super::probe::Answer;

/// Lower case, without spaces, underscores and hyphens.
fn squash(text: &str) -> String {
    js::to_lower_case(text)
        .chars()
        .filter(|&c| !(js::is_js_whitespace(c) || c == '_' || c == '-'))
        .collect()
}

fn title_case(text: &str) -> String {
    text.split(|c| js::is_js_whitespace(c) || c == '_' || c == '-')
        .filter_map(|part| {
            let mut chars = part.chars();
            let first = chars.next()?;
            Some(format!(
                "{}{}",
                first.to_uppercase(),
                js::to_lower_case(chars.as_str())
            ))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn subscription_label(subscription: &str) -> String {
    let known = match squash(subscription).as_str() {
        "claudemaxsubscription" | "claudemax5xsubscription" | "max" | "maxplan" | "max5" => "Max",
        "claudemax20xsubscription" | "max20" => "Ultra",
        "claudeenterprisesubscription" | "enterprise" => "Enterprise",
        "claudeteamsubscription" | "team" => "Team",
        "claudeprosubscription" | "pro" => "Pro",
        "claudefreesubscription" | "free" => "Free",
        _ => return title_case(subscription),
    };
    known.to_owned()
}

fn subscription_auth_label(subscription: &str) -> String {
    let label = subscription_label(subscription);
    let squashed = squash(&label);
    match (
        squashed.starts_with("claude"),
        squashed.ends_with("subscription"),
    ) {
        (true, true) => label,
        (true, false) => format!("{label} Subscription"),
        (false, true) => format!("Claude {label}"),
        (false, false) => format!("Claude {label} Subscription"),
    }
}

fn filled(value: &Option<String>) -> bool {
    value.as_deref().is_some_and(|value| !value.is_empty())
}

fn has_api_key(answer: &Answer) -> bool {
    filled(&answer.api_key_source) && answer.api_key_source.as_deref() != Some("none")
}

/// Only `tokenSource: "none"` with nothing else to go on means signed out.
pub fn signed_in(answer: &Answer) -> bool {
    answer
        .api_provider
        .as_deref()
        .is_some_and(|provider| provider != "firstParty")
        || answer.token_source.as_deref() != Some("none")
        || has_api_key(answer)
        || filled(&answer.email)
        || filled(&answer.subscription_type)
}

/// The `auth` object of a signed-in instance. `endpoint` is the origin of a
/// base URL that is not Anthropic's own.
pub fn describe(answer: &Answer, endpoint: Option<&str>) -> Value {
    let mut auth = json!({"status": "authenticated"});
    if let Some(email) = answer.email.as_deref().filter(|email| !email.is_empty()) {
        auth["email"] = email.into();
    }
    let token_is_key = answer.token_source.as_deref().is_some_and(|source| {
        matches!(
            squash(source).as_str(),
            "apikey" | "anthropicapikey" | "anthropicauthtoken"
        )
    });
    let subscription = answer
        .subscription_type
        .as_deref()
        .filter(|subscription| !subscription.is_empty());
    let (kind, label) = if answer.api_provider.as_deref() == Some("bedrock") {
        ("bedrock".to_owned(), "Amazon Bedrock".to_owned())
    } else if let Some(endpoint) = endpoint {
        auth["endpoint"] = endpoint.into();
        (
            "customEndpoint".to_owned(),
            "Custom API endpoint".to_owned(),
        )
    } else if token_is_key || has_api_key(answer) {
        ("apiKey".to_owned(), "Claude API Key".to_owned())
    } else if let Some(subscription) = subscription {
        (
            subscription.to_owned(),
            subscription_auth_label(subscription),
        )
    } else {
        return auth;
    };
    auth["type"] = kind.into();
    auth["label"] = label.into();
    auth
}

/// The base URL if it is an HTTP one that is not Anthropic's API, as its origin.
pub fn custom_endpoint(base_url: Option<&str>) -> Option<String> {
    let url = url::Url::parse(js::trim(base_url?)).ok()?;
    let host = url.host_str().filter(|host| !host.is_empty())?;
    (matches!(url.scheme(), "http" | "https") && host != "api.anthropic.com")
        .then(|| url.origin().ascii_serialization())
}
