//! The line under a sent message that says it went to another model, account or effort than the one
//! before (`resolveSwitchNote` and `switchNoteDetails` for a message's own `modelSwitch`).

use crate::catalog::{self, Catalog, REASONING};
use crate::wire::{ModelSelection, ModelSwitch};

/// One side of the change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct End {
    pub instance: String,
    /// What changed, as this side has it; empty where only the account did and its sign says it.
    pub words: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub from: End,
    pub to: End,
    /// The account changed: each side shows its sign.
    pub accounts: bool,
    /// Both sides whole: account, model and effort.
    pub detail: String,
}

/// The variant choice that sends no variant.
const DEFAULT_VARIANT: &str = "t3:default";

struct Side<'a> {
    instance: &'a str,
    driver: Option<&'a str>,
    account: String,
    model: Option<String>,
    effort: Option<String>,
    /// The model has a control for how hard it thinks.
    thinks: bool,
}

fn plain(label: &str) -> String {
    let words: Vec<&str> = label.split_whitespace().collect();
    words.join(" ").to_lowercase()
}

fn stated(value: &str) -> String {
    let value = if value == DEFAULT_VARIANT {
        "Default"
    } else {
        value
    };
    value.to_owned()
}

fn side<'a>(catalog: &'a Catalog, selection: &'a ModelSelection) -> Side<'a> {
    let instance = selection.instance_id.as_str();
    let provider = catalog.any(instance);
    let listed = provider.and_then(|provider| provider.known(&selection.model));
    let slug = selection.model.trim();
    let one =
        listed.and_then(|model| { model.traits.iter() }.find(|one| one.select && one.thinks()));
    let said = |id: &str| {
        let option = selection.options.iter().find(|option| option.id == id)?;
        option.value.as_str()
    };
    let effort = match one {
        None => { REASONING.iter() }
            .filter_map(|id| said(id))
            .map(str::trim)
            .find(|value| !value.is_empty())
            .map(stated),
        Some(one) => {
            let usual = || catalog::chosen(selection, one)?.value.as_str();
            let value = said(&one.id).or_else(usual).map(str::trim);
            value.filter(|value| !value.is_empty()).map(|value| {
                let same = |id: &str| plain(id) == plain(value);
                let choice =
                    { one.choices.iter() }.find(|choice| choice.value.as_str().is_some_and(same));
                let label = choice.map(|choice| choice.label.trim());
                let label = label.filter(|label| !label.is_empty());
                label.map_or_else(|| stated(value), str::to_owned)
            })
        }
    };
    let entry = catalog.list.provider(instance);
    Side {
        instance,
        driver: provider.map(|provider| provider.driver.as_str()),
        account: entry.map_or_else(|| instance.to_owned(), |entry| entry.name.clone()),
        model: match listed {
            Some(model) => Some(model.short.clone()),
            None => (!slug.is_empty()).then(|| slug.to_owned()),
        },
        thinks: one.is_some() || listed.is_none() && effort.is_some(),
        effort,
    }
}

/// None where the two run alike as far as a person sees.
#[must_use]
pub fn note(catalog: &Catalog, switch: &ModelSwitch) -> Option<Note> {
    let (from, to) = (side(catalog, &switch.from), side(catalog, &switch.to));
    let differ = |one: &Option<String>, other: &Option<String>| {
        let both = one.as_deref().zip(other.as_deref());
        both.is_some_and(|(one, other)| plain(one) != plain(other))
    };
    let accounts = from.instance != to.instance;
    let model = differ(&from.model, &to.model);
    let effort = differ(&from.effort, &to.effort) && (!model || from.thinks && to.thinks);
    if !accounts && !model && !effort {
        return None;
    }
    let named = accounts && from.driver.is_some() && from.driver == to.driver;
    let end = |side: &Side<'_>| {
        let account = named.then_some(side.account.as_str());
        let words = [
            account,
            side.model.as_deref().filter(|_| model),
            side.effort.as_deref().filter(|_| effort),
        ];
        let words: Vec<&str> = { words.into_iter().flatten() }
            .filter(|words| !words.is_empty())
            .collect();
        End {
            instance: side.instance.to_owned(),
            words: words.join(" "),
        }
    };
    let whole = |side: &Side<'_>| {
        let runs = [side.model.as_deref(), side.effort.as_deref()];
        let runs: Vec<&str> = runs.into_iter().flatten().collect();
        let all = [side.account.clone(), runs.join(" ")];
        let all: Vec<String> = all.into_iter().filter(|one| !one.is_empty()).collect();
        all.join(" \u{b7} ")
    };
    Some(Note {
        accounts,
        detail: format!("{} \u{2192} {}", whole(&from), whole(&to)),
        from: end(&from),
        to: end(&to),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn a_message_says_what_it_changed_as_the_web_app_does() {
        let recorded: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/model-switch.json"))
                .expect("the recorded answers");
        let catalog = Catalog::read(&json!({"providers": recorded["providers"]}));
        let cases = recorded["cases"].as_array().expect("cases");
        assert!(cases.len() > 10);
        for case in cases {
            let read = |key: &str| serde_json::from_value(case[key].clone()).expect("a selection");
            let switch = ModelSwitch {
                from: read("from"),
                to: read("to"),
            };
            let got = note(&catalog, &switch).map(|note| {
                json!({"from": note.from.words, "to": note.to.words, "accounts": note.accounts,
                    "detail": note.detail})
            });
            assert_eq!(got.unwrap_or(Value::Null), case["note"], "{case}");
        }
    }
}
