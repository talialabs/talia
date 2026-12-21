//! Comparing model selections.

use talia_contracts::ProviderOptionSelectionValue;
use talia_model::ModelSelection;

#[derive(PartialEq)]
enum OptionValue<'a> {
    Text(&'a str),
    Flag(bool),
}

/// The options sorted by id, keeping the order of equal ids.
fn canonical(selection: &ModelSelection) -> Vec<(&str, OptionValue<'_>)> {
    let options = selection.options.iter().flat_map(|options| options.iter());
    let mut options: Vec<(&str, OptionValue<'_>)> = options
        .map(|option| {
            let value = match &option.value {
                ProviderOptionSelectionValue::TrimmedNonEmptyString(text) => {
                    OptionValue::Text(text.as_str())
                }
                ProviderOptionSelectionValue::Bool(flag) => OptionValue::Flag(*flag),
            };
            (option.id.as_str(), value)
        })
        .collect();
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
