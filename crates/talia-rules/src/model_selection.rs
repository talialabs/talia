//! Comparing model selections.

use talia_contracts::{ProviderOptionSelectionValue, ProviderOptionSelections};
use talia_model::ModelSelection;
use talia_prims::js;

#[derive(PartialEq)]
enum OptionValue<'a> {
    Text(&'a str),
    Flag(bool),
}

/// The options as upstream's decoder holds them (an old object form becomes a
/// list, without blank keys and values), sorted by id, keeping the order of
/// equal ids.
fn canonical(selection: &ModelSelection) -> Vec<(&str, OptionValue<'_>)> {
    let mut options: Vec<(&str, OptionValue<'_>)> = match &selection.options {
        None => Vec::new(),
        Some(ProviderOptionSelections::Array(list)) => list
            .iter()
            .map(|option| {
                let value = match &option.value {
                    ProviderOptionSelectionValue::TrimmedNonEmptyString(text) => {
                        OptionValue::Text(text.as_str())
                    }
                    ProviderOptionSelectionValue::Bool(flag) => OptionValue::Flag(*flag),
                };
                (option.id.as_str(), value)
            })
            .collect(),
        Some(ProviderOptionSelections::Variant1(object)) => object
            .iter()
            .filter_map(|(key, value)| {
                let id = js::trim(key);
                let value = match value {
                    serde_json::Value::String(text) => {
                        { Some(js::trim(text)).filter(|text| !text.is_empty()) }
                            .map(OptionValue::Text)
                    }
                    serde_json::Value::Bool(flag) => Some(OptionValue::Flag(*flag)),
                    _ => None,
                };
                value.filter(|_| !id.is_empty()).map(|value| (id, value))
            })
            .collect(),
    };
    // JavaScript compares strings by UTF-16 code units.
    options.sort_by(|(left, _), (right, _)| left.encode_utf16().cmp(right.encode_utf16()));
    options
}

/// Same instance, model and options (`shared/model.ts`,
/// `modelSelectionsEqual`).
#[must_use]
pub fn model_selections_equal(left: &ModelSelection, right: &ModelSelection) -> bool {
    left.instance_id == right.instance_id
        && left.model == right.model
        && canonical(left) == canonical(right)
}
