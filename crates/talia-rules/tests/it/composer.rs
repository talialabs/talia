use serde_json::{Value, json};
use talia_contracts::{LenientVec, OrchestrationMessageContextRecordsItem as Record};
use talia_prims::js;
use talia_rules as rules;

use crate::support::check;

#[test]
fn matches_upstream() {
    check(
        include_str!("../data/cases_composer.jsonl"),
        |case| match case.function {
            "project_composer_context_for_provider" => {
                let records: LenientVec<Record> = case.arg("records");
                json!(rules::project_composer_context_for_provider(
                    case.text("text"),
                    &records
                ))
            }
            "collect_composer_context_references" => {
                let text = case.text("text");
                Value::Array(
                    rules::collect_composer_context_references(text)
                        .into_iter()
                        .map(|found| {
                            json!([
                                found.kind,
                                found.context_id,
                                found.label,
                                found.image,
                                found.source,
                                js::utf16_len(&text[..found.start]),
                            ])
                        })
                        .collect(),
                )
            }
            "expand_assistant_citations_for_provider" => {
                json!(rules::expand_assistant_citations_for_provider(
                    case.text("text")
                ))
            }
            "sanitize_composer_context_label" => {
                json!(rules::sanitize_composer_context_label(
                    case.text("label"),
                    case.text("kind")
                ))
            }
            other => panic!("no arm for {other}"),
        },
    );
}
