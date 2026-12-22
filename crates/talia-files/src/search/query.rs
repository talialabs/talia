//! What upstream does to a file query around the engine: which words fold
//! case, the filters it applies itself to symlinks, and how it ranks them.

use std::collections::{HashMap, HashSet};

use super::glob::Glob;
use super::results::{Entry, Listing};

/// What JavaScript's `\s` matches.
pub(crate) fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

pub(crate) fn words(query: &str) -> impl Iterator<Item = &str> {
    query.split(is_js_space).filter(|word| !word.is_empty())
}

/// `[*?]|\{[^}]*,`
fn is_glob_word(word: &str) -> bool {
    word.contains(['*', '?'])
        || word.split('{').skip(1).any(|rest| {
            rest.split('}')
                .next()
                .is_some_and(|in_braces| in_braces.contains(','))
        })
}

/// The extension of a bare `*.ext` word.
fn extension_of(word: &str) -> Option<&str> {
    word.strip_prefix("*.")
        .filter(|rest| !rest.is_empty() && !rest.contains(['*', '?', '{', '}', '/']))
}

/// fff matches plain words smart-case but globs case-sensitively, so only
/// plain words fold.
pub(crate) fn lowercase_plain_words(query: &str) -> String {
    let mut out = String::with_capacity(query.len());
    for piece in query.split_inclusive(is_js_space) {
        let word = piece.trim_end_matches(is_js_space);
        if is_glob_word(word) {
            out.push_str(word);
        } else {
            out.push_str(&word.to_lowercase());
        }
        out.push_str(&piece[word.len()..]);
    }
    out
}

/// A lone word that fff reads as a path rather than as words.
pub(crate) fn is_lone_fuzzy_path(query: &str) -> bool {
    let trimmed = query.trim_matches(is_js_space);
    !trimmed.contains(is_js_space)
        && (trimmed.starts_with('/')
            || (trimmed.ends_with('/') && !trimmed.starts_with(['*', '!', '\\'])))
}

enum Exclusion {
    Extension(String),
    Glob(Glob),
    Folders(String),
    Within(String),
}

impl Exclusion {
    fn new(word: &str) -> Self {
        if let Some(extension) = extension_of(word) {
            return Self::Extension(format!(".{}", extension.to_lowercase()));
        }
        if is_glob_word(word) {
            return Self::Glob(Glob::new(word));
        }
        let needle = word.to_lowercase();
        // fff reads a word with a leading or trailing slash as whole folders.
        if needle.starts_with('/') || needle.ends_with('/') {
            return Self::Folders(format!("/{}/", needle.trim_matches('/')));
        }
        Self::Within(needle)
    }

    fn excludes(&self, path: &str) -> bool {
        match self {
            Self::Extension(extension) => path.to_lowercase().ends_with(extension),
            Self::Glob(glob) => glob.matches(path),
            Self::Folders(folders) => format!("/{}", path.to_lowercase()).contains(folders),
            Self::Within(needle) => path.to_lowercase().contains(needle),
        }
    }
}

struct Filters<'a> {
    fuzzy: Vec<&'a str>,
    extensions: Vec<String>,
    globs: Vec<Glob>,
    exclusions: Vec<Exclusion>,
}

impl<'a> Filters<'a> {
    /// The filter words of a query, read the way fff reads them.
    fn parse(query: &'a str) -> Self {
        let mut filters = Self {
            fuzzy: Vec::new(),
            extensions: Vec::new(),
            globs: Vec::new(),
            exclusions: Vec::new(),
        };
        for word in words(query) {
            // fff reads `!` plus fewer than three characters as ordinary text.
            if word.starts_with('!') && word.encode_utf16().count() > 3 {
                filters.exclusions.push(Exclusion::new(&word[1..]));
            } else if let Some(extension) = extension_of(word) {
                filters
                    .extensions
                    .push(format!(".{}", extension.to_lowercase()));
            } else if is_glob_word(word) {
                filters.globs.push(Glob::new(word));
            } else {
                filters.fuzzy.push(word);
            }
        }
        filters
    }

    fn matches(&self, path: &str) -> bool {
        (self.extensions.is_empty() || {
            let lower = path.to_lowercase();
            self.extensions.iter().any(|e| lower.ends_with(e.as_str()))
        }) && self.globs.iter().all(|glob| glob.matches(path))
            && !self.exclusions.iter().any(|x| x.excludes(path))
    }

    /// Lower is better; `None` when `path` does not match.
    fn score(&self, path: &str) -> Option<i64> {
        if !self.matches(path) {
            return None;
        }
        let lower: Vec<u16> = path.to_lowercase().encode_utf16().collect();
        self.fuzzy.iter().try_fold(0, |total, word| {
            let word: Vec<u16> = word.encode_utf16().collect();
            Some(total + score_subsequence(&lower, &word)?)
        })
    }
}

/// `scoreSubsequenceMatch` of upstream's `shared/searchRanking.ts`.
fn score_subsequence(value: &[u16], query: &[u16]) -> Option<i64> {
    if query.is_empty() {
        return Some(0);
    }
    let mut at = 0;
    let mut from = 0;
    let mut first = None;
    let mut previous: Option<usize> = None;
    let mut gaps = 0;
    while at < query.len() {
        if value.len().saturating_sub(from) < query.len() - at {
            return None;
        }
        let pair = (0xd800..=0xdbff).contains(&query[at])
            && query
                .get(at + 1)
                .is_some_and(|low| (0xdc00..=0xdfff).contains(low));
        let step = if pair { 2 } else { 1 };
        let wanted = &query[at..at + step];
        let found = from + value.get(from..)?.windows(step).position(|w| w == wanted)?;
        let first_at = *first.get_or_insert(found);
        if let Some(previous) = previous {
            gaps += found - previous - 1;
        }
        previous = Some(found + step - 1);
        from = found + step;
        at += step;
        if at == query.len() {
            let span = found + step - first_at - query.len();
            let length = (value.len() as i64 - query.len() as i64).min(64);
            return Some((first_at * 2 + gaps * 3 + span) as i64 + length);
        }
    }
    None
}

/// Puts the symlinks the engine does not index among what it found, by
/// upstream's ranking. `link_paths` are all the links of the workspace.
pub(crate) fn merge_symlink_matches(
    indexed: Listing,
    link_paths: &HashSet<String>,
    symlinks: &[Entry],
    query: &str,
    limit: usize,
) -> Listing {
    if link_paths.is_empty() {
        return indexed;
    }
    // The watcher indexes links made after the scan, under a kind of its own
    // choosing, so a path it already returned takes the link's kind.
    let by_path: HashMap<&str, &Entry> = symlinks.iter().map(|e| (e.path.as_str(), e)).collect();
    let filters = Filters::parse(query);
    let score = |entry: &Entry| filters.score(&entry.path).unwrap_or(i64::MAX);
    let indexed_paths: HashSet<&str> = indexed.entries.iter().map(|e| e.path.as_str()).collect();
    let mut pending: Vec<(i64, &Entry)> = symlinks
        .iter()
        .filter(|entry| !indexed_paths.contains(entry.path.as_str()))
        .map(|entry| (score(entry), entry))
        .filter(|(score, _)| *score != i64::MAX)
        .collect();
    pending.sort_by_key(|(score, _)| *score);

    let mut pending = pending.into_iter().peekable();
    let mut entries: Vec<Entry> = Vec::new();
    for found in &indexed.entries {
        let entry = if link_paths.contains(&found.path) {
            by_path.get(found.path.as_str()).copied()
        } else {
            Some(found)
        };
        let Some(entry) = entry else {
            continue;
        };
        if pending.peek().is_some() {
            let own = score(entry);
            while let Some((_, better)) = pending.next_if(|(score, _)| *score < own) {
                entries.push(better.clone());
            }
        }
        entries.push(entry.clone());
        if entries.len() > limit {
            break;
        }
    }
    while entries.len() <= limit
        && let Some((_, entry)) = pending.next()
    {
        entries.push(entry.clone());
    }
    let truncated = indexed.truncated || entries.len() > limit;
    entries.truncate(limit);
    Listing { entries, truncated }
}
