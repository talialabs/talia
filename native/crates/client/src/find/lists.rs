//! What is found in a list by typing over it, as each of the web app's lists has it. Of each rule here
//! is how the words of a row are made alike, once for a row, and what of the query has to be in them.

use icu_normalizer::DecomposingNormalizerBorrowed;
use icu_properties::CodePointMapData;
use icu_properties::props::{GeneralCategory, GeneralCategoryGroup};

use crate::palette;
use crate::places::pulls;

/// A title of a thread (`threadTitleMatchesQuery`): without case and accents.
#[must_use]
pub fn title(words: &str) -> String {
    palette::folded_words(&without_accents(words))
}

/// Each word by itself, wherever it is in the title; those in quotes together.
#[must_use]
pub fn in_title(query: &str) -> Vec<String> {
    let query = palette::folded(&without_accents(query));
    match palette::in_quotes(&query) {
        Some(phrase) => vec![phrase.to_owned()],
        None => query.split_whitespace().map(str::to_owned).collect(),
    }
}

/// A name with what stands under it and its id (`foldSearchText`): without case, and without the
/// accents of Latin letters.
#[must_use]
pub fn name(words: &str) -> String {
    pulls::fold(words)
}

/// The query as it is typed.
#[must_use]
pub fn in_name(query: &str) -> Vec<String> {
    vec![name(query.trim())]
}

/// A name or an id in a list that Base UI filters (`useComboboxFilter`): without case and accents, and
/// one sign or space is as good as another, so that "multilingual v2" finds "multilingual_v2". To be
/// asked each by itself: a "." alone finds what has a sign or a space in its name or in its id.
#[must_use]
pub fn label(words: &str) -> String {
    let category = CodePointMapData::<GeneralCategory>::new();
    let sign = |letter: char| {
        letter.is_whitespace() || GeneralCategoryGroup::Punctuation.contains(category.get(letter))
    };
    // Of every script, not of Latin letters alone.
    let plain = without_accents(&name(words));
    plain
        .chars()
        .map(|letter| if sign(letter) { ' ' } else { letter })
        .collect()
}

/// The query as it is typed.
#[must_use]
pub fn in_label(query: &str) -> Vec<String> {
    vec![label(query.trim())]
}

/// `foldLatinDiacritics`.
fn without_accents(text: &str) -> String {
    if text.is_ascii() {
        return text.to_owned();
    }
    let mut plain = String::new();
    for letter in text.chars() {
        // Case goes afterwards: a great letter may be folded as its small one.
        let small = letter.to_lowercase().next().unwrap_or(letter);
        match pulls::plain(small) {
            Some(folded) => plain.push_str(folded),
            None => plain.push(letter),
        }
    }
    let plain = DecomposingNormalizerBorrowed::new_nfkd().normalize(&plain);
    let accent = |letter: &char| ('\u{300}'..='\u{36f}').contains(letter);
    plain.chars().filter(|letter| !accent(letter)).collect()
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;

    #[derive(Deserialize)]
    struct Case {
        words: String,
        query: String,
        title: bool,
        name: bool,
        label: bool,
    }

    #[derive(Deserialize)]
    struct Row {
        name: String,
        id: String,
        query: String,
        found: bool,
    }

    #[derive(Deserialize)]
    struct Recorded {
        words: Vec<Case>,
        rows: Vec<Row>,
    }

    /// The answers of the web app's own code: `tests/upstream/find_in_lists.mjs`.
    #[test]
    fn what_is_found_is_what_the_web_app_finds() {
        let Recorded { words: all, rows } = serde_json::from_str(include_str!(
            "../../tests/upstream/expected/find_in_lists.json"
        ))
        .expect("the recorded answers");
        let has = |words: String, asked: Vec<String>| asked.iter().all(|one| words.contains(one));
        let mut wrong = Vec::new();
        for case in &all {
            let (words, query) = (case.words.as_str(), case.query.as_str());
            for (rule, is, should) in [
                ("title", has(title(words), in_title(query)), case.title),
                ("name", has(name(words), in_name(query)), case.name),
                ("label", has(label(words), in_label(query)), case.label),
            ] {
                if is != should {
                    wrong.push(format!("{rule}: {query:?} in {words:?}: {is}"));
                }
            }
        }
        for Row {
            name,
            id,
            query,
            found,
        } in &rows
        {
            let is = [name, id].map(|words| has(label(words), in_label(query)));
            if is.contains(&true) != *found {
                wrong.push(format!("{query:?} in {name:?} or {id:?}: {is:?}"));
            }
        }
        assert!(all.len() > 100 && rows.len() > 100, "the recorded answers");
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}
