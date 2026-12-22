//! `server.checkSecretSource` (`secrets/SecretCheck.ts`): the "check" button
//! beside a setting that names a secret. It reads that one secret afresh and
//! never answers with it.

use serde_json::{Value, json};
use talia_contracts::SecretReference;
use talia_kernel::{ProviderSnapshots, SecretReader, secret_label};

/// Reads `reference` once more. A readable secret also rebuilds the provider
/// instances that read it, from that same read.
pub(crate) async fn check(
    reader: Option<&dyn SecretReader>,
    providers: Option<&dyn ProviderSnapshots>,
    reference: &SecretReference,
) -> Value {
    let read = match reader {
        Some(reader) => reader.read(std::slice::from_ref(reference), true).await,
        None => Vec::new(),
    };
    let value = read.first().and_then(Option::as_ref);
    let readable = value.filter(|secret| !talia_prims::js::trim(secret.reveal()).is_empty());
    let Some(value) = readable else {
        let label = secret_label(reader, reference);
        return json!({
            "_tag": "Failed",
            "detail": format!(
                "Could not read this secret from \"{label}\". Check the provider's settings and that its store is unlocked."
            ),
        });
    };
    if let Some(providers) = providers {
        providers.secret_checked(reference, value).await;
    }
    json!({ "_tag": "Resolved" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_provider_that_is_not_there_is_answered_as_upstream_answers_it() {
        let recorded: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected-secret-check.json"))
                .unwrap();
        for case in recorded.as_array().unwrap() {
            let reference = serde_json::from_value(case["reference"].clone()).unwrap();
            assert_eq!(check(None, None, &reference).await, case["answer"]);
        }
    }
}
