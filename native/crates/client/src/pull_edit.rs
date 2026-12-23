//! What a person changes about a pull request itself: its labels, who is asked to review it, its
//! title and its description.

use icu_normalizer::DecomposingNormalizerBorrowed;
use serde::Deserialize;

use crate::commits::pulls::Detail;
use crate::lenient;

/// How many names one write takes (`PULL_REQUEST_CHANGE_BATCH_LIMIT`).
pub const BATCH: usize = 25;

/// A label the repository has.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Label {
    pub name: String,
    pub color: Option<String>,
    pub description: Option<String>,
    pub is_applied: bool,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Labels {
    #[serde(deserialize_with = "lenient::rows")]
    pub candidates: Vec<Label>,
    pub truncated: bool,
}

/// A person or a team who can be asked for a review.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Person {
    pub login: String,
    pub name: Option<String>,
    pub id: String,
    pub kind: String,
    pub is_requested: bool,
    pub suggestion: Option<String>,
}

impl Person {
    /// What tells a person from a team of the same id.
    #[must_use]
    pub fn key(&self) -> String {
        format!("{}:{}", self.kind, self.id)
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct People {
    #[serde(deserialize_with = "lenient::rows")]
    pub candidates: Vec<Person>,
    pub truncated: bool,
}

/// A list the host sent; none where it cannot be read.
#[must_use]
pub fn parse<T: serde::de::DeserializeOwned>(answer: serde_json::Value) -> Option<T> {
    serde_json::from_value(answer).ok()
}

/// Without case, and accented Latin letters as their plain ones (`foldSearchText`).
#[must_use]
pub fn fold(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    let mut latin = false;
    for letter in text.to_lowercase().chars() {
        let plain = match letter {
            'đ' | 'ð' => "d",
            'ł' | 'ŀ' => "l",
            'ø' => "o",
            'æ' => "ae",
            'œ' => "oe",
            'þ' => "th",
            'ħ' => "h",
            'ı' => "i",
            'ß' => "ss",
            'ŋ' => "n",
            'ŧ' => "t",
            'ŉ' => "n",
            'ĸ' => "q",
            'ς' => "σ",
            _ => "",
        };
        if !plain.is_empty() {
            folded.push_str(plain);
            latin = plain.is_ascii();
            continue;
        }
        // The accents of a Latin letter, also when they are written after it.
        if ('\u{300}'..='\u{36f}').contains(&letter) {
            if !latin {
                folded.push(letter);
            }
            continue;
        }
        latin = letter.is_ascii_alphabetic()
            || ('\u{c0}'..'\u{250}').contains(&letter)
            || ('\u{1e00}'..'\u{1f00}').contains(&letter)
            // Also Latin script: the "fi" ligatures and the full-width letters.
            || ('\u{fb00}'..='\u{fb06}').contains(&letter)
            || ('\u{ff41}'..='\u{ff5a}').contains(&letter);
        if latin {
            let parts = DecomposingNormalizerBorrowed::new_nfkd()
                .normalize(letter.encode_utf8(&mut [0; 4]))
                .into_owned();
            folded.extend(
                parts
                    .chars()
                    .filter(|c| !('\u{300}'..='\u{36f}').contains(c)),
            );
        } else {
            folded.push(letter);
        }
    }
    folded
}

/// The labels whose name or description holds what was typed, in the host's order.
#[must_use]
pub fn matching_labels<'a>(labels: &'a [Label], query: &str) -> Vec<&'a Label> {
    let needle = fold(query.trim());
    labels
        .iter()
        .filter(|label| {
            let about = label.description.as_deref().unwrap_or_default();
            needle.is_empty() || fold(&format!("{} {about}", label.name)).contains(&needle)
        })
        .collect()
}

/// What to ask the host for; none where the loaded page already answers.
#[must_use]
pub fn host_query(loaded: Option<&People>, searchable: bool, query: &str) -> Option<String> {
    let query = query.trim();
    let cut = loaded.is_some_and(|loaded| loaded.truncated);
    (searchable && cut && !query.is_empty()).then(|| query.to_owned())
}

/// Those loaded that match, and those only the host's search found.
#[must_use]
pub fn matching_people<'a>(
    loaded: &'a [Person],
    searched: &'a [Person],
    query: &str,
) -> Vec<&'a Person> {
    let needle = fold(query.trim());
    let found = |person: &Person| {
        needle.is_empty()
            || searched.iter().any(|one| one.key() == person.key())
            || fold(&person.login).contains(&needle)
            || fold(person.name.as_deref().unwrap_or_default()).contains(&needle)
    };
    let new = |one: &&Person| !loaded.iter().any(|known| known.key() == one.key());
    loaded
        .iter()
        .filter(|person| found(person))
        .chain(searched.iter().filter(new))
        .collect()
}

/// Suggested people first, then who has been asked, then everyone else; each with its heading,
/// which there is only where the first two have someone.
#[must_use]
pub fn grouped(people: Vec<&Person>) -> Vec<(Option<&'static str>, &Person)> {
    let headed = people
        .iter()
        .any(|person| person.is_requested || person.suggestion.is_some());
    let rank = |person: &Person| match (person.is_requested, person.suggestion.is_some()) {
        (true, _) => 1,
        (false, true) => 0,
        (false, false) => 2,
    };
    let mut people = people;
    people.sort_by_key(|person| rank(person));
    let mut last = None;
    people
        .into_iter()
        .map(|person| {
            let words = ["Suggested", "Already asked", "Everyone with access"][rank(person)];
            let heading = (headed && last != Some(words)).then_some(words);
            last = Some(words);
            (heading, person)
        })
        .collect()
}

/// Why the list may be missing people. `searched` is the host's answer to what is typed now:
/// none while it is on its way, else whether it too was cut short, or its refusal.
#[must_use]
pub fn truncation(
    loaded: Option<&People>,
    searchable: bool,
    query: &str,
    searched: Option<Result<bool, &str>>,
) -> Option<String> {
    if !loaded.is_some_and(|loaded| loaded.truncated) {
        return None;
    }
    let words = if !searchable {
        "This repository has more people with access than are listed here. Ask for the rest on \
         the host."
    } else if query.trim().is_empty() {
        "This repository has more people with access than are listed here. Search to find them."
    } else {
        match searched? {
            Err(error) => {
                return Some(format!(
                    "Only the people already listed are matched: the host search failed. {error}"
                ));
            }
            Ok(true) => "More people match than the host returned. Keep typing to narrow it down.",
            Ok(false) => return None,
        }
    };
    Some(words.to_owned())
}

/// A pick that differs from what the host has. Nothing is sent until the picker closes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pick<T> {
    pub item: T,
    pub selected: bool,
}

/// Whether this one is ticked.
#[must_use]
pub fn is_selected<T>(draft: &[(String, Pick<T>)], key: &str, host: bool) -> bool {
    let picked = draft.iter().find(|(of, _)| of == key);
    picked.map_or(host, |(_, pick)| pick.selected)
}

/// Ticks or unticks; back to what the host has is no change.
pub fn toggle<T>(draft: &mut Vec<(String, Pick<T>)>, key: &str, item: T, host: bool) {
    let selected = !is_selected(draft, key, host);
    let at = draft.iter().position(|(of, _)| of == key);
    let pick = Pick { item, selected };
    match at {
        Some(at) if selected == host => {
            draft.remove(at);
        }
        Some(at) => draft[at].1 = pick,
        None if selected != host => draft.push((key.to_owned(), pick)),
        None => {}
    }
}

/// What to put on and what to take off, against what the host has now.
#[must_use]
pub fn changes<T>(
    draft: Vec<(String, Pick<T>)>,
    host: impl Fn(&str, &T) -> bool,
) -> (Vec<T>, Vec<T>) {
    let (mut add, mut remove) = (Vec::new(), Vec::new());
    for (key, pick) in draft {
        if pick.selected == host(&key, &pick.item) {
            continue;
        }
        if pick.selected {
            add.push(pick.item);
        } else {
            remove.push(pick.item);
        }
    }
    (add, remove)
}

/// Whether the title and the description may be rewritten.
#[must_use]
pub fn can_edit(detail: &Detail) -> bool {
    let capable = detail.capabilities.edit.as_ref();
    if !capable.is_some_and(|edit| edit.change_request) {
        return false;
    }
    if let Some(may) = detail.viewer_permissions.edit_change_request {
        return may;
    }
    let author = detail.author.as_ref().map(|author| author.login.as_str());
    let own = detail
        .viewer
        .as_deref()
        .zip(author)
        .is_some_and(|(viewer, author)| {
            viewer.trim().to_lowercase() == author.trim().to_lowercase()
        });
    own || detail
        .viewer_permissions
        .actions
        .iter()
        .any(|one| one == "merge")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_what_the_web_app_does() {
        let expected: serde_json::Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/pull_edit.json"))
                .expect("the web app's answers");
        for case in expected["folds"].as_array().expect("folds") {
            let text = case["text"].as_str().expect("a text");
            assert_eq!(fold(text), case["folded"], "{text}");
        }
        for case in expected["people"].as_array().expect("people") {
            let read = |key: &str| -> People {
                serde_json::from_value(case[key].clone()).expect("people")
            };
            let (loaded, searched) = (read("loaded"), read("searched"));
            let query = case["query"].as_str().expect("a query");
            let found: Vec<String> =
                matching_people(&loaded.candidates, &searched.candidates, query)
                    .iter()
                    .map(|person| person.key())
                    .collect();
            assert_eq!(serde_json::json!(found), case["found"], "{query}");
        }
        for case in expected["labels"].as_array().expect("labels") {
            let labels: Vec<Label> =
                serde_json::from_value(case["labels"].clone()).expect("labels");
            let query = case["query"].as_str().expect("a query");
            let found: Vec<&str> = matching_labels(&labels, query)
                .iter()
                .map(|label| label.name.as_str())
                .collect();
            assert_eq!(serde_json::json!(found), case["found"], "{query}");
        }
        for case in expected["edits"].as_array().expect("edits") {
            let detail: Detail = serde_json::from_value(case["detail"].clone()).expect("a detail");
            assert_eq!(can_edit(&detail), case["can"], "{}", case["detail"]);
        }
    }

    #[test]
    fn only_what_differs_from_the_host_is_sent() {
        let mut draft = Vec::new();
        toggle(&mut draft, "bug", "bug", false);
        toggle(&mut draft, "lamp", "lamp", true);
        toggle(&mut draft, "sea", "sea", false);
        toggle(&mut draft, "sea", "sea", false);
        assert!(!is_selected(&draft, "lamp", true));
        // The host put "bug" on meanwhile: it is not sent again.
        let (add, remove) = changes(draft, |key, _| key == "bug" || key == "lamp");
        assert_eq!((add, remove), (vec![], vec!["lamp"]));
    }
}
