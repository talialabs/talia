//! The letters on an account's tab (`providerInstanceDisplay.ts`): two for a name, and others
//! where two accounts of one kind would get the same.

use std::sync::LazyLock;

use regex::Regex;
use unicode_normalization::UnicodeNormalization as _;
use unicode_segmentation::UnicodeSegmentation as _;

/// What a mark that cannot supply an initial is made of.
static MARKS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^[\p{M}\u{200d}]*$").ok());
/// Punctuation, which separates words. An apostrophe is kept: inside a word it stays.
static PUNCTUATION: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\p{P}--['’]]+").ok());
/// Where a single camel-case word splits.
static HUMP: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(\p{Ll})(\p{Lu})").ok());

fn visible(text: &str) -> bool {
    !MARKS.as_ref().is_some_and(|marks| marks.is_match(text))
}

/// Whole characters as they are seen: a flag, a joined emoji, a letter with its marks.
fn glyphs(text: &str) -> impl Iterator<Item = &str> {
    text.graphemes(true).filter(|one| visible(one))
}

fn first_glyph(word: &str) -> String {
    glyphs(word)
        .next()
        .map_or_else(String::new, str::to_uppercase)
}

fn split(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|word| word.trim_matches(['\'', '’']))
        .filter(|word| visible(word))
        .map(str::to_owned)
        .collect()
}

fn words(name: &str) -> Vec<String> {
    let name: String = name.nfc().collect();
    let apart = PUNCTUATION
        .as_ref()
        .map(|marks| marks.replace_all(&name, " "));
    let words = split(apart.as_deref().unwrap_or(&name));
    match (words.as_slice(), HUMP.as_ref()) {
        // One word written as `workAccount` is two.
        ([only], Some(hump)) => split(&hump.replace_all(only, "$1 $2")),
        _ => words,
    }
}

fn of_words(words: &[String]) -> String {
    match words {
        [] => String::new(),
        [only] => glyphs(only).take(2).collect::<String>().to_uppercase(),
        [first, second, ..] => first_glyph(first) + &first_glyph(second),
    }
}

/// Two letters for a name (`providerInstanceInitials`): of its two first words, or of its one.
#[must_use]
pub fn initials(name: &str) -> String {
    of_words(&words(name))
}

/// What says whose sign an account's can be taken for.
pub(super) struct Sibling<'a> {
    pub driver: &'a str,
    /// For an agent of the ACP registry: which one, since each has its own icon.
    pub agent: Option<&'a str>,
    pub enabled: bool,
    pub name: &'a str,
}

impl Sibling<'_> {
    /// Whether `other` looks like this one (`isBadgeSibling`). An account that is turned off
    /// does not count against one that is on.
    fn like(&self, other: &Sibling) -> bool {
        other.driver == self.driver
            && (!self.enabled || other.enabled)
            && (self.driver != "acpRegistry" || other.agent == self.agent)
    }
}

/// The pairs that tell `name` from the others of `group`, which all got the same, best first:
/// without the words they all start with.
fn apart(name: &str, group: &[&str]) -> Vec<String> {
    let lower = |name: &&str| -> Vec<String> {
        words(name).iter().map(|word| word.to_lowercase()).collect()
    };
    let all: Vec<Vec<String>> = group.iter().map(lower).collect();
    let Some((first, rest)) = all.split_first() else {
        return Vec::new();
    };
    let shared = (0..first.len())
        .take_while(|at| rest.iter().all(|words| words.get(*at) == first.get(*at)))
        .count();
    let words = words(name);
    let own = words.get(shared..).unwrap_or_default();
    let (Some(start), Some(before), Some(next)) = (
        words.first(),
        shared.checked_sub(1).and_then(|at| words.get(at)),
        own.first(),
    ) else {
        return Vec::new();
    };
    vec![
        of_words(own),
        first_glyph(start) + &first_glyph(next),
        first_glyph(before) + &first_glyph(next),
    ]
}

/// The letters of `all[one]` (`resolveProviderInstanceInitials`). Every account that looks like
/// it is given its letters in turn, and each pick is kept, so that no two end up alike.
pub(super) fn told(all: &[Sibling], one: usize) -> String {
    let Some(entry) = all.get(one) else {
        return String::new();
    };
    let siblings: Vec<(usize, &Sibling)> = all
        .iter()
        .enumerate()
        .filter(|(_, other)| entry.like(other))
        .collect();
    let plain: Vec<String> = siblings.iter().map(|(_, one)| initials(one.name)).collect();
    let mut taken = plain.clone();
    for ((at, sibling), own) in siblings.iter().zip(&plain) {
        let group: Vec<&str> = siblings
            .iter()
            .zip(&plain)
            .filter(|(_, other)| *other == own)
            .map(|((_, one), _)| one.name)
            .collect();
        let told = (group.len() > 1)
            .then(|| {
                let pairs = apart(sibling.name, &group);
                pairs
                    .into_iter()
                    .find(|pair| !pair.is_empty() && !taken.contains(pair))
            })
            .flatten()
            .unwrap_or_else(|| own.clone());
        if *at == one {
            return told;
        }
        taken.push(told);
    }
    initials(entry.name)
}
