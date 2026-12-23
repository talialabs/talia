//! The models `@` offers in the message field, and what is written for one
//! (`rankComposerModelMentions`, `matchComposerModelItems`): every word typed must start a word of
//! one of a model's names, and then they are in the order of the list's search.

use icu_normalizer::ComposingNormalizerBorrowed;

use super::{Entry, Listed, ModelList};
use talia_prims::js;

use crate::model_search;

/// How many are offered (`COMPOSER_MODEL_MENTION_LIMIT`).
const LIMIT: usize = 8;

/// One model `@` offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mention<'a> {
    pub instance: &'a str,
    pub driver: &'a str,
    pub slug: &'a str,
    pub label: &'a str,
    /// Where it runs, or else the provider's name.
    pub description: &'a str,
}

/// What is written into the message for a model (`formatComposerModelMention`). No `@`, which
/// would make it a file.
#[must_use]
pub fn written(instance: &str, slug: &str) -> String {
    format!("model:{instance}/{slug}")
}

fn folded(text: &str) -> String {
    let lower = js::to_lower_case(text);
    ComposingNormalizerBorrowed::new_nfc()
        .normalize(&lower)
        .into_owned()
}

/// What is looked for, one spelling after the other. A model mention holds no spaces, so `:`, `/`
/// and `-` part words too. One letter would fill the menu with models.
fn spellings(typed: &str) -> Vec<String> {
    let spaced = folded(typed).replace([':', '/'], " ");
    let spaced = js::trim(&spaced).to_owned();
    let parted = spaced.replace('-', " ");
    let parted = js::trim(&parted).to_owned();
    let letters = parted.split_whitespace().flat_map(str::encode_utf16);
    match letters.count() {
        0 | 1 => Vec::new(),
        _ if parted == spaced => vec![spaced],
        _ => vec![spaced, parted],
    }
}

fn starts_a_word(names: &str, word: &str) -> bool {
    names.char_indices().any(|(at, _)| {
        let before = names[..at].chars().next_back();
        names[at..].starts_with(word) && !before.is_some_and(char::is_alphanumeric)
    })
}

fn holds(entry: &Entry, model: &Listed, words: &str) -> bool {
    let names = [
        &model.full,
        model.short.as_deref().unwrap_or_default(),
        &model.slug,
        model.backend.as_deref().unwrap_or_default(),
        &entry.driver,
        &entry.name,
    ];
    let names = folded(&names.join(" "));
    let mut words = words.split_whitespace();
    words.all(|word| starts_a_word(&names, word))
}

impl ModelList {
    /// Those `typed` finds, the best first. Nothing typed finds none; a legacy model, which the
    /// picker folds away, is not offered.
    #[must_use]
    pub fn mentioned(&self, typed: &str) -> Vec<Mention<'_>> {
        for words in spellings(typed) {
            let ready = self.providers.iter().filter(|entry| entry.ready);
            let literal: Vec<(&Entry, &Listed)> = ready
                .flat_map(|entry| entry.models.iter().map(move |model| (entry, model)))
                .filter(|(_, model)| !model.legacy && !model.unavailable)
                .filter(|(entry, model)| holds(entry, model, &words))
                .collect();
            let mut ranked =
                model_search::rank(literal, &words, |(entry, model)| model_search::Searchable {
                    driver: &entry.driver,
                    provider: &entry.name,
                    name: &model.full,
                    slug: &model.slug,
                    short: model.short.as_deref(),
                    backend: model.backend.as_deref(),
                    favourite: false,
                });
            if ranked.is_empty() {
                continue;
            }
            ranked.truncate(LIMIT);
            let offered = ranked.into_iter().map(|(entry, model)| Mention {
                instance: &entry.instance,
                driver: &entry.driver,
                slug: &model.slug,
                label: &model.name,
                description: model.backend.as_deref().unwrap_or(&entry.name),
            });
            return offered.collect();
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    /// What the web app's own code answered (`tests/upstream/model_mentions.mjs`).
    #[test]
    fn offers_the_models_the_web_app_offers() {
        let kept = include_str!("../../tests/upstream/expected/model_mentions.json");
        let kept: Value = serde_json::from_str(kept).expect("the answers");
        let providers = kept["providers"].as_array().expect("providers");
        let providers: Vec<Value> = (providers.iter())
            .map(|one| {
                let mut one = one.clone();
                one["enabled"] = json!(one["off"] != true);
                one["status"] = json!("ready");
                one
            })
            .collect();
        let list = ModelList::read(&json!({"providers": providers, "settings": {}}));
        for query in kept["queries"].as_array().expect("queries") {
            let typed = query["query"].as_str().expect("a query");
            let found: Vec<Value> = (list.mentioned(typed).into_iter())
                .map(|one| {
                    json!({"mention": written(one.instance, one.slug), "label": one.label,
                        "description": one.description})
                })
                .collect();
            assert_eq!(Value::from(found), query["found"], "{typed:?}");
        }
    }
}
