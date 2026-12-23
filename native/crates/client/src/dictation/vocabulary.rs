//! Names and terms to spell the person's way: the dictionary's edits (the web app's
//! `DictionaryEditor`) and what of the dictionaries goes with a recording
//! (`resolveSpeechVocabulary`). Spellings are not brought to one Unicode form, as the web app does.

use serde::{Deserialize, Serialize};

/// The most words of a dictionary, and the most other spellings of one.
const WORDS: usize = 100;
pub const ALIASES: usize = 8;
/// The longest spelling, as JavaScript counts it.
pub const LONGEST: usize = 50;

/// A word with the ways it is heard wrong (`SpeechCustomWord`).
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct Word {
    pub term: String,
    #[serde(default)]
    pub aliases: Vec<String>,
}

/// One blank between words, and none around them.
fn tidy(spelling: &str) -> String {
    let words = spelling.split(|c: char| c.is_whitespace() || c == '\u{feff}');
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    words.join(" ")
}

fn key(spelling: &str) -> String {
    spelling.trim().to_lowercase()
}

fn fits(spelling: &str) -> bool {
    spelling.encode_utf16().count() <= LONGEST
}

fn known(words: &[Word]) -> Vec<String> {
    let spellings = words
        .iter()
        .flat_map(|word| std::iter::once(&word.term).chain(&word.aliases));
    spellings.map(|one| one.to_lowercase()).collect()
}

/// The dictionary with the words typed, apart by commas or lines, that it does not have. None when
/// "Add" is off: nothing is new, or one does not fit.
#[must_use]
pub fn added(words: &[Word], typed: &str) -> Option<Vec<Word>> {
    let mut seen = known(words);
    let mut new = Vec::new();
    for term in typed.split([',', '\n']).map(tidy) {
        let lower = term.to_lowercase();
        if !lower.is_empty() && !seen.contains(&lower) {
            seen.push(lower);
            new.push(term);
        }
    }
    let can =
        !new.is_empty() && new.iter().all(|term| fits(term)) && words.len() + new.len() <= WORDS;
    can.then(|| {
        let new = new.into_iter().map(|term| Word {
            term,
            aliases: Vec::new(),
        });
        words.iter().cloned().chain(new).collect()
    })
}

/// The dictionary with another spelling of `term`. None when it is not taken: empty, too long or
/// known already.
#[must_use]
pub fn aliased(words: &[Word], term: &str, typed: &str) -> Option<Vec<Word>> {
    let alias = tidy(typed);
    if alias.is_empty() || !fits(&alias) || known(words).contains(&alias.to_lowercase()) {
        return None;
    }
    let mut words = words.to_vec();
    for word in &mut words {
        if word.term == term && word.aliases.len() < ALIASES {
            word.aliases.push(alias.clone());
        }
    }
    Some(words)
}

/// What goes with a recording: the dictionary, the project's spellings before the person's, and
/// the hints it does not have. A hint only steers the recognition.
#[must_use]
pub fn vocabulary(project: &[Word], personal: &[Word], hints: &[&str]) -> (Vec<Word>, Vec<String>) {
    let mut seen: Vec<String> = Vec::new();
    let mut fresh = |spelling: &str| {
        let key = key(spelling);
        let fresh = !seen.contains(&key);
        if fresh {
            seen.push(key);
        }
        fresh
    };
    let mut words = Vec::new();
    for word in project.iter().chain(personal) {
        if fresh(&word.term) {
            let aliases = word.aliases.iter().filter(|alias| fresh(alias));
            words.push(Word {
                term: word.term.clone(),
                aliases: aliases.cloned().collect(),
            });
        }
    }
    words.truncate(WORDS);
    let mut seen: Vec<String> = words
        .iter()
        .flat_map(|word| std::iter::once(&word.term).chain(&word.aliases))
        .map(|one| key(one))
        .collect();
    let mut steering = Vec::new();
    for hint in hints {
        let term = tidy(hint);
        if !term.is_empty() && fits(&term) && !seen.contains(&key(&term)) {
            seen.push(key(&term));
            steering.push(term);
        }
    }
    (words, steering)
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn read<T: for<'a> Deserialize<'a>>(value: &Value) -> T {
        T::deserialize(value).expect("as the script wrote it")
    }

    #[test]
    fn the_words_are_the_web_apps() {
        let text = include_str!("../../tests/upstream/expected/vocabulary.json");
        let cases: Vec<Value> = serde_json::from_str(text).expect("JSON");
        assert!(cases.len() > 100);
        for case in &cases {
            let words: Vec<Word> = read(&case["words"]);
            let draft: String = read(&case["draft"]);
            let expected: Option<Vec<Word>> = read(&case["added"]);
            assert_eq!(added(&words, &draft), expected, "{case}");
            let term: String = read(&case["term"]);
            let value: String = read(&case["value"]);
            let expected: Option<Vec<Word>> = read(&case["aliased"]);
            assert_eq!(aliased(&words, &term, &value), expected, "{case}");
            let personal: Vec<Word> = read(&case["personal"]);
            let hints: Vec<String> = read(&case["hints"]);
            let hints: Vec<&str> = hints.iter().map(String::as_str).collect();
            let (all, steering) = vocabulary(&words, &personal, &hints);
            let expected = &case["vocabulary"];
            let custom: Vec<Word> = read(&expected["speechCustomWords"]);
            assert_eq!(all, custom, "{case}");
            let expected: Vec<String> = read(&expected["speechHints"]);
            assert_eq!(steering, expected, "{case}");
        }
    }
}
