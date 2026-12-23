//! What the list says of a provider that the server can set up (`shouldOfferModelPickerSetup`,
//! `getProviderStatusMessage`).

use serde_json::Value;

use crate::limits::driver_name;

/// The words to show with the button that leads to its setup, where one is offered. `models` is
/// whether it lists any.
pub(super) fn offered(provider: &Value, ready: bool, models: bool) -> Option<String> {
    let driver = provider["driver"].as_str().unwrap_or_default();
    let can_set_up = driver == "antigravity"
        || provider["setup"]["canAuthenticate"] == true
        || provider["setup"]["canInstall"] == true;
    let missing = provider["installed"] == false;
    let signed_out = provider["auth"]["status"] == "unauthenticated";
    let needed = provider["enabled"] == true
        && provider["status"] != "disabled"
        && can_set_up
        && (!ready || missing || signed_out || !models);
    needed.then(|| words(provider, driver, missing, signed_out).replace('`', ""))
}

fn words(provider: &Value, driver: &str, missing: bool, signed_out: bool) -> String {
    let said = |value: &Value| {
        let words = value.as_str().filter(|words| !words.is_empty());
        words.map(str::to_owned)
    };
    let advice = &provider["compatibilityAdvisory"];
    if !signed_out
        && advice["status"] == "broken"
        && let Some(words) = said(&advice["message"])
    {
        return words;
    }
    if let Some(words) = said(&provider["message"]) {
        return words;
    }
    let kind = driver_name(driver);
    if missing {
        return format!("Open provider setup to install {kind} on this environment.");
    }
    if signed_out {
        return if driver == "antigravity" {
            "Open provider setup to sign in with Google.".to_owned()
        } else {
            "Open provider setup to sign in.".to_owned()
        };
    }
    let name = provider["displayName"].as_str().map(str::trim);
    let name = name.filter(|name| !name.is_empty()).unwrap_or(kind);
    match provider["status"].as_str() {
        Some("error") => format!("{name} provider is unavailable."),
        Some("warning") => format!("{name} provider has limited availability."),
        _ => "No models are available for this provider.".to_owned(),
    }
}
