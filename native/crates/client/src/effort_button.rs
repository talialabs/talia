//! What the button of a model's effort says (`describeComposerEffort`, `buildTraitsTriggerDisplay`):
//! how hard the model thinks, whether it answers faster, and whether it works in workflows.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

use crate::catalog::{self, Choice, Model, Trait};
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

const ULTRATHINK: &str = "Ultrathink";

/// Where a message says "ultrathink", which sets Claude's level in the place of what is chosen
/// (`readPromptUltrathink`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Typed {
    /// Only as the `Ultrathink:` before it, of so many bytes. A pick takes that away.
    Prefix(usize),
    /// In the text itself: the level cannot be changed.
    Body,
}

/// The list of the model that the words of a message rule, and where they do
/// (`getPromptControlledTraits`): the first one, where it has a level that is typed.
#[must_use]
pub fn typed<'a>(model: &'a Model, words: &str) -> Option<(&'a Trait, Typed)> {
    static WORD: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"(?i-u:\bultrathink\b)").ok());
    let first = model.traits.iter().find(|one| one.select)?;
    if !first.choices.iter().any(|choice| choice.typed) {
        return None;
    }
    let word = WORD.as_ref()?;
    if !word.is_match(words) {
        return None;
    }
    let prefix = before(words);
    let place = if prefix == 0 || word.is_match(&words[prefix..]) {
        Typed::Body
    } else {
        Typed::Prefix(prefix)
    };
    Some((first, place))
}

/// How many bytes of a message are the `Ultrathink:` before it and the space after that.
fn before(words: &str) -> usize {
    static PREFIX: LazyLock<Option<Regex>> = LazyLock::new(|| {
        let space = r"[\t\n\x0B\x0C\r \x{a0}\x{1680}\x{2000}-\x{200a}\x{2028}\x{2029}\x{202f}\x{205f}\x{3000}\x{feff}]";
        Regex::new(&format!(r"\A(?i-u:Ultrathink):{space}*")).ok()
    });
    let found = PREFIX.as_ref().and_then(|prefix| prefix.find(words));
    found.map_or(0, |found| found.end())
}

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

fn options() -> Said {
    Said {
        bars: None,
        words: vec![OPTIONS.to_owned()],
        ultracode: false,
        detail: OPTIONS.to_owned(),
    }
}

/// The same for a model that is unavailable now, of what was chosen for it ([`Catalog::saved`]).
///
/// [`Catalog::saved`]: catalog::Catalog::saved
#[must_use]
pub fn said_of_saved(model: &Model, selection: &ModelSelection) -> Said {
    said(model, selection, "", false).unwrap_or_else(options)
}

/// Whether a tier answers faster, which the web app reads off its name (`getTraitsSpeedDisplay`).
fn faster(choice: &Choice) -> bool {
    matches!(choice.label.as_str(), "Fast" | "Ultrafast")
}

/// None for a model without any of these options. `words`: the message in the field. `as_bars`:
/// the levels are drawn, not named.
#[must_use]
pub fn said(model: &Model, selection: &ModelSelection, words: &str, as_bars: bool) -> Option<Said> {
    let is_speed = |one: &Trait| one.select && one.id == "serviceTier";
    let is_switch = |one: &Trait, id: &str| !one.select && one.id == id;
    let told = |one: &&Trait| {
        one.thinks() || matches!(one.id.as_str(), "serviceTier" | "fastMode" | "ultracode")
    };
    let told: Vec<&Trait> = model.traits.iter().filter(told).collect();
    if told.is_empty() {
        // One choice alone is nothing to choose.
        let choices = |one: &Trait| !one.select || one.offered().count() > 1;
        return model.traits.iter().any(choices).then(options);
    }
    let thinks = |select: bool| {
        let mut all = told.iter().copied();
        all.find(|one| one.thinks() && one.select == select && !is_speed(one))
    };
    let reasoning = thinks(true).or_else(|| thinks(false));

    let typed = typed(model, words).map(|(one, _)| one);
    let ultrathink = reasoning.is_some() && reasoning == typed;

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
            if faster(choice) {
                fast.get_or_insert_with(|| choice.label.clone());
                continue;
            }
            if choice.value == "default" && one.choices.iter().any(faster) {
                usual = Some(choice.label.clone());
                continue;
            }
        }
        let label = if typed.is_some() && one.select && Some(*one) == reasoning {
            Some(ULTRATHINK.to_owned())
        } else {
            level(one, selection)
        };
        if let Some(label) = label.filter(|label| !label.is_empty()) {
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
        .filter(|_| as_bars && !ultrathink)
        .and_then(|one| catalog::bars(one, &catalog::chosen(selection, one)?.value));
    let word = match reasoning.filter(|_| bars.is_none()) {
        Some(_) if ultrathink => Some(ULTRATHINK.to_owned()),
        Some(one) => level(one, selection),
        None => None,
    };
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

/// The list whose level the keys change, and the level above the one that counts, or below with
/// `down`. None where the words of the message set it (`getReasoningTraitStep`).
#[must_use]
pub fn step<'a>(
    model: &'a Model,
    selection: &ModelSelection,
    words: &str,
    down: bool,
) -> Option<(&'a Trait, Value)> {
    let one = model.traits.iter().find(|one| !one.steps.is_empty())?;
    let typed = match typed(model, words) {
        Some((_, Typed::Body)) => return None,
        Some((ruled, Typed::Prefix(_))) => ruled == one,
        None => false,
    };
    // A typed level keeps its place among the others.
    let from = typed.then(|| json!("ultrathink"));
    let value = catalog::step(selection, one, from.as_ref(), down)?;
    Some((one, value))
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
            let prompt = case["prompt"].as_str().expect("a prompt");
            let words = said(model, &selection, prompt, false);
            let place = match typed(model, prompt) {
                None => "none",
                Some((_, Typed::Prefix(_))) => "prefix",
                Some((_, Typed::Body)) => "body",
            };
            assert_eq!(place, case["typed"], "{case}");
            for (down, key) in [(false, "up"), (true, "down")] {
                let got = step(model, &selection, prompt, down).map(|(one, value)| {
                    // A step takes the word away that would set the level again.
                    let from = match typed(model, prompt) {
                        Some((ruled, Typed::Prefix(prefix))) if ruled == one => prefix,
                        _ => 0,
                    };
                    json!({"value": value, "prompt": &prompt[from..]})
                });
                assert_eq!(got.unwrap_or(Value::Null), case[key], "{key} {case}");
            }
            let got = words.map(|said| {
                json!({"words": said.words, "ultracode": said.ultracode, "detail": said.detail})
            });
            assert_eq!(got.unwrap_or(Value::Null), case["said"], "{case}");
        }
    }

    #[test]
    fn the_options_of_a_model_that_is_unavailable_are_said_as_the_web_app_does() {
        let cases: Vec<Value> = serde_json::from_str(include_str!(
            "../tests/upstream/expected/saved-options.json"
        ))
        .expect("the recorded answers");
        assert!(cases.len() > 8);
        let catalog = Catalog::read(&json!({"providers": [
            {"instanceId": "one", "driver": "codex", "models": []}]}));
        for case in cases {
            let selection: ModelSelection = serde_json::from_value(
                json!({"instanceId": "one", "model": "m", "options": case["options"]}),
            )
            .expect("a selection");
            assert!(catalog.shown(&selection).unavailable);
            let saved = catalog.saved(&selection);
            assert_eq!(saved.is_some(), catalog.has_options(&selection));
            let said = saved.as_ref().map(|model| {
                let said = said_of_saved(model, &selection);
                json!({"words": said.words, "ultracode": said.ultracode, "detail": said.detail})
            });
            assert_eq!(said.unwrap_or(Value::Null), case["said"], "{case}");
            let traits = saved.map(|model| model.traits).unwrap_or_default();
            let lines: Vec<Value> = { traits.iter() }
                .map(|one| {
                    let choice = catalog::chosen(&selection, one).expect("what was chosen");
                    json!([one.label, choice.label])
                })
                .collect();
            assert_eq!(json!(lines), case["lines"], "{case}");
        }
    }
}
