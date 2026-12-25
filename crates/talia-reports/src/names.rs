//! Finding a name that is known, however a text writes it.

use unicode_normalization::UnicodeNormalization as _;

use crate::is_public;
use crate::vocabulary::is_plain;

/// The fewest letters of a name that is looked for inside other words too.
const JOINED: usize = 6;
/// What may stand between the parts of a name: another sign, a new line, `%20`.
const BETWEEN: &str = r"(?:%20|[^\p{L}\p{N}]){0,4}";

/// The letters and digits alone, small and without accents: a name stays the
/// same however it is written or broken over lines.
fn joined(text: &str) -> String {
    text.replace("%20", " ")
        .nfd()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// `secret-engine` of the branch `feat/secret-engine`, `rocket` of the
/// repository `acme/rocket`: what people say of a longer name. One plain word
/// says nothing, and as a name it would hold back every report with it.
pub fn last_part(name: &str) -> Option<&str> {
    let name = name.trim_end_matches('/');
    let name = name.strip_suffix(".git").unwrap_or(name);
    let part = name.rsplit(['/', '\\', ':']).next()?;
    (part.len() < name.len() && !is_plain(&part.to_lowercase())).then_some(part)
}

/// The names and their last parts, but for those that are no secret.
fn known(private: &[String]) -> impl Iterator<Item = &str> {
    private
        .iter()
        .flat_map(|name| [Some(name.as_str()), last_part(name)])
        .flatten()
        .map(str::trim)
        .filter(|name| !is_public(name))
}

/// Those of the names that a part of `text` can have. There may be thousands,
/// and each part is asked about on its own.
pub(crate) fn that_may_be_in<'a>(
    text: &str,
    private: impl Iterator<Item = &'a String>,
) -> Vec<String> {
    let text = joined(text);
    let is_there = |name: &str| {
        let name = joined(name);
        !name.is_empty() && text.contains(&name)
    };
    private
        .filter(|name| is_there(name) || last_part(name).is_some_and(is_there))
        .cloned()
        .collect()
}

/// A pattern for each name that may be in `text`.
pub(crate) fn patterns(text: &str, private: &[String]) -> Vec<String> {
    let text = joined(text);
    let is_there = |name: &&str| {
        let name = joined(name);
        name.chars().count() >= 3 && text.contains(&name)
    };
    let pattern = |name: &str| {
        let mut parts = vec![String::new()];
        let mut before = None;
        for letter in name.nfc() {
            // `RocketLaunchpad` has two parts as well.
            let new = letter.is_uppercase() && before.is_some_and(char::is_lowercase);
            if !letter.is_alphanumeric() || new {
                parts.push(String::new());
            }
            if let Some(part) = parts.last_mut()
                && letter.is_alphanumeric()
            {
                part.push(letter);
            }
            before = Some(letter);
        }
        parts.retain(|part| !part.is_empty());
        let parts = parts.join(BETWEEN);
        format!(r"(?<![\p{{L}}\p{{N}}]){parts}(?![\p{{L}}\p{{N}}])")
    };
    known(private).filter(is_there).map(pattern).collect()
}

/// Whether one of the names is in the text in any writing. One of fewer than
/// [`JOINED`] letters would be in many words; `clean` finds it as a word.
pub(crate) fn one_is_in(text: &str, private: &[String]) -> bool {
    let text = joined(text);
    known(private)
        .map(joined)
        .any(|name| name.chars().count() >= JOINED && text.contains(&name))
}
