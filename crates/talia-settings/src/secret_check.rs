//! `server.checkSecretSource` (`secrets/SecretCheck.ts`): the "check" button
//! beside a setting that names a secret of a secret provider. talia reads no
//! secret provider, so no reference resolves; the answer says why.

use serde_json::{Value, json};

/// The answer for `reference` (a `SecretReference`) under `secret_providers`,
/// the settings' table of providers. Never a secret's value.
pub(crate) fn check(secret_providers: &Value, reference: &Value) -> Value {
    let id = reference["provider"].as_str().unwrap_or_default();
    let detail = match secret_providers.get(id) {
        // The name the user gave it, or its id when it has none.
        Some(provider) => {
            let label = provider["label"].as_str().map(str::trim);
            let label = label.filter(|label| !label.is_empty()).unwrap_or(id);
            format!(
                "talia cannot read secrets from \"{label}\": it supports no secret provider yet."
            )
        }
        // Upstream's words for a provider that is not there.
        None => format!(
            "Could not read this secret from \"{id}\". Check the provider's settings and that its store is unlocked."
        ),
    };
    json!({ "_tag": "Failed", "detail": detail })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_provider_that_is_not_there_is_answered_as_upstream_answers_it() {
        let recorded: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected-secret-check.json"))
                .unwrap();
        for case in recorded.as_array().unwrap() {
            assert_eq!(check(&json!({}), &case["reference"]), case["answer"]);
        }
    }

    #[test]
    fn a_provider_that_is_there_is_one_talia_does_not_support() {
        let providers = json!({
            "work": { "kind": "one_password", "label": "  Work vault ", "config": {} },
            "bare": { "kind": "one_password", "label": " ", "config": {} },
        });
        let ask = |provider| {
            check(
                &providers,
                &json!({ "provider": provider, "reference": "op://a/b/c" }),
            )
        };
        assert_eq!(
            ask("work"),
            json!({
                "_tag": "Failed",
                "detail": "talia cannot read secrets from \"Work vault\": it supports no secret provider yet.",
            })
        );
        assert_eq!(
            ask("bare")["detail"],
            "talia cannot read secrets from \"bare\": it supports no secret provider yet."
        );
        // As upstream words a provider that was removed.
        assert_eq!(
            ask("gone")["detail"],
            "Could not read this secret from \"gone\". Check the provider's settings and that its store is unlocked."
        );
    }
}
