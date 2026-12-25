//! What the button of a model's effort says (`describeComposerEffort`, `buildTraitsTriggerDisplay`):
//! how hard the model thinks, whether it answers faster, and whether it works in workflows.

use serde_json::json;

use crate::catalog::{self, Model, Trait};
use crate::thread::agent_model::tier_speed;
use crate::wire::ModelSelection;

#[derive(Clone, Debug, PartialEq)]
pub struct Said {
    /// The level as bars, how many and how many of them filled; none where its name is said.
    pub bars: Option<(usize, usize)>,
    /// What stands on the button beside its sign, the level first.
    pub words: Vec<String>,
    pub ultracode: bool,
    /// All of it in words, for the pointer and the screen reader.
    pub detail: String,
}

/// What a model answers with that thinks at one level and has a speed, unless it is another
/// (refurnish's word; the redesign says "Fast mode").
const NORMAL: &str = "Normal";
/// The button of a model that has only options of other kinds, as refurnish names it.
const OPTIONS: &str = "Options";

fn switched(one: &Trait, selection: &ModelSelection) -> bool {
    catalog::chosen(selection, one).is_some_and(|choice| choice.value == json!(true))
}

/// What the level says of itself.
fn level(one: &Trait, selection: &ModelSelection) -> Option<String> {
    if !one.select {
        let state = if switched(one, selection) {
            "On"
        } else {
            "Off"
        };
        return Some(format!("{} {state}", one.label));
    }
    let choice = catalog::chosen(selection, one).map(|choice| choice.label.clone());
    choice.or_else(|| (one.id == "thinking").then(|| one.label.clone()))
}

/// None for a model without any of these options. `as_bars`: the levels are drawn, not named.
#[must_use]
pub fn said(model: &Model, selection: &ModelSelection, as_bars: bool) -> Option<Said> {
    let is_speed = |one: &Trait| one.select && one.id == "serviceTier";
    let is_switch = |one: &Trait, id: &str| !one.select && one.id == id;
    let told = |one: &&Trait| {
        one.thinks() || matches!(one.id.as_str(), "serviceTier" | "fastMode" | "ultracode")
    };
    let told: Vec<&Trait> = model.traits.iter().filter(told).collect();
    if told.is_empty() {
        // One choice alone is nothing to choose.
        let choices = |one: &Trait| !one.select || one.offered().count() > 1;
        return model.traits.iter().any(choices).then(|| Said {
            bars: None,
            words: vec![OPTIONS.to_owned()],
            ultracode: false,
            detail: OPTIONS.to_owned(),
        });
    }
    let thinks = |select: bool| {
        let mut all = told.iter().copied();
        all.find(|one| one.thinks() && one.select == select && !is_speed(one))
    };
    let reasoning = thinks(true).or_else(|| thinks(false));

    let mut fast: Option<String> = None;
    let mut labels: Vec<String> = Vec::new();
    let mut thought: Option<usize> = None;
    let mut ultracode = false;
    let mut usual = None;
    for one in &told {
        if is_switch(one, "fastMode") {
            usual.get_or_insert_with(|| NORMAL.to_owned());
            if switched(one, selection) {
                fast.get_or_insert_with(|| "Fast".to_owned());
            }
            continue;
        }
        if is_switch(one, "ultracode") {
            if switched(one, selection) {
                ultracode = true;
                labels.push(one.label.clone());
            }
            continue;
        }
        let choice = catalog::chosen(selection, one);
        if is_speed(one)
            && let Some(choice) = choice
        {
            if tier_speed(choice).is_some() {
                fast.get_or_insert_with(|| choice.label.clone());
                continue;
            }
            if choice.value == "default" && one.choices.iter().any(|one| tier_speed(one).is_some())
            {
                usual = Some(choice.label.clone());
                continue;
            }
        }
        if let Some(label) = level(one, selection).filter(|label| !label.is_empty()) {
            if one.select && one.thinks() {
                thought.get_or_insert(labels.len());
            }
            labels.push(label);
        }
    }
    if let Some(fast) = &fast {
        match thought {
            Some(at) => labels[at] = format!("{} {fast}", labels[at]),
            None => labels.push(fast.clone()),
        }
    } else if labels.is_empty() {
        labels.extend(usual);
    }
    let bars = reasoning
        .filter(|_| as_bars)
        .and_then(|one| catalog::bars(one, &catalog::chosen(selection, one)?.value));
    let word = { reasoning.filter(|_| bars.is_none()) }.and_then(|one| level(one, selection));
    let mut words: Vec<String> = word.into_iter().chain(fast).collect();
    let mut detail = labels.join(" \u{b7} ");
    if detail.is_empty() {
        NORMAL.clone_into(&mut detail);
    }
    if words.is_empty() && bars.is_none() {
        words.push(detail.clone());
    }
    Some(Said {
        bars,
        words,
        ultracode,
        detail,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::catalog::Catalog;

    #[test]
    fn the_button_says_the_effort_the_speed_and_ultracode_as_the_web_app_does() {
        let cases: Vec<Value> = serde_json::from_str(include_str!(
            "../tests/upstream/expected/effort-button.json"
        ))
        .expect("the recorded answers");
        assert!(cases.len() > 10);
        for case in cases {
            let catalog = Catalog::read(&json!({"providers": [{
                "instanceId": "one", "driver": "claudeAgent", "models": [{
                    "slug": "m", "name": "M",
                    "capabilities": {"optionDescriptors": case["descriptors"]}}]}]}));
            let selection: ModelSelection = serde_json::from_value(
                json!({"instanceId": "one", "model": "m", "options": case["options"]}),
            )
            .expect("a selection");
            let model = catalog.model(&selection).expect("the model");
            let words = said(model, &selection, false);
            let got = words.map(|said| {
                json!({"words": said.words, "ultracode": said.ultracode, "detail": said.detail})
            });
            assert_eq!(got.unwrap_or(Value::Null), case["said"], "{case}");
        }
    }
}
