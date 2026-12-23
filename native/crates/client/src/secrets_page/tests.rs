//! Against what the web app's own code makes of the same (`tests/upstream/secrets_page.mjs`), and
//! what is the native app's own.

use serde_json::{Value, json};

use super::*;

fn expected() -> Value {
    serde_json::from_str(include_str!(
        "../../tests/upstream/expected/secrets_page.json"
    ))
    .expect("the expectations")
}

fn cases<'a>(all: &'a Value, key: &str) -> &'a [Value] {
    let cases = all[key].as_array().expect("cases");
    assert!(!cases.is_empty());
    cases
}

#[test]
fn a_saved_provider_is_read_as_the_web_app_reads_it() {
    for case in cases(&expected(), "saved") {
        let held = provider("id", &case["provider"]);
        assert_eq!(held.account.as_deref(), case["account"].as_str(), "{case}");
        assert_eq!(held.label, string(&case["draft"], "name"), "{case}");
        let account = held.account.unwrap_or_default();
        assert_eq!(account, string(&case["draft"], "account"), "{case}");
    }
}

#[test]
fn a_draft_is_saved_or_refused_as_the_web_app_does() {
    let all = expected();
    let existing: Vec<Provider> = cases(&all, "taken")
        .iter()
        .map(|id| provider(id.as_str().expect("an id"), &Value::Null))
        .collect();
    for case in cases(&all, "drafts") {
        let draft = Draft {
            name: string(case, "name"),
            account: string(case, "account"),
        };
        let made = entry(draft, &existing, case["editing"].as_str());
        match made {
            Ok(made) => {
                let made =
                    json!({ "id": made.id, "label": made.label, "account": made.account });
                assert_eq!(made, case["entry"], "{case}");
            }
            Err(issues) => {
                assert_eq!(issues.name, case["issues"]["name"].as_str(), "{case}");
                assert_eq!(issues.account, case["issues"]["account"].as_str(), "{case}");
                assert!(case["entry"].is_null(), "{case}");
            }
        }
    }
}

#[test]
fn what_reads_from_a_provider_is_named_as_the_web_app_names_it() {
    let all = expected();
    for case in cases(&all, "uses") {
        let found = uses(&all["settings"], string(case, "id"));
        assert_eq!(json!(found), case["labels"], "{case}");
    }
}

#[test]
fn a_save_and_a_removal_send_only_the_one_provider() {
    let entry = Entry {
        id: "work".to_owned(),
        label: "Work".to_owned(),
        account: "acme".to_owned(),
    };
    let saved = save(&entry);
    assert_eq!(saved.method, UPDATE);
    assert!(!saved.asks_again(), "a change is never sent twice");
    assert_eq!(
        saved.payload,
        json!({ "patch": { "secretProviders": { "work": {
            "kind": "one_password", "label": "Work", "config": { "account": "acme" },
        } } } })
    );
    assert_eq!(
        remove("work").payload,
        json!({ "patch": { "secretProviders": { "work": null } } })
    );
}

#[test]
fn the_providers_keep_their_order_and_the_page_its_gates() {
    let settings = json!({ "secretProviders": {
        "b": { "kind": "one_password", "label": "B", "config": { "account": "b" } },
        "a": { "kind": "vault", "label": "A" },
    } });
    let held = providers(&settings);
    assert_eq!(held[0].id, "b");
    assert_eq!(held[1].kind, "vault");
    assert_eq!(held[1].account, None);
    assert!(providers(&Value::Null).is_empty());

    let config = json!({ "featureFlags": { "secretProviders": true } });
    assert!(offered(&config) && !managed(&config));
    let config = json!({ "secretProviderSettings": true });
    assert!(managed(&config) && !offered(&config));
}
