//! Filtering the threads by project, and searching inside messages: the requests, and what their
//! answers mean. After upstream's `threadSearch.ts`, `paletteSearch.ts` and `useThreadSearch`.

use std::io;
use std::ops::Range;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::client::Call;
use crate::shell::ThreadRow;
use crate::store::Store;

pub const METHOD: &str = "orchestration.searchThreads";
/// How long the field rests before the server is asked (`THREAD_SEARCH_DEBOUNCE_MS`).
pub const DEBOUNCE_MS: i64 = 120;
/// Longer queries are cut to this many UTF-16 units before they are sent.
const QUERY_MAX: usize = 200;
/// The most threads listed for their titles (`titleLimit`).
const TITLE_LIMIT: usize = 50;

/// The file of the projects each server's list was last filtered by, by the server's id.
const SCOPE: &str = "project-scope.json";

impl Store {
    /// The projects a server's list was last filtered by; none means all.
    #[must_use]
    pub fn project_scope(&self, environment_id: &str) -> Vec<String> {
        let ids = self.scopes().remove(environment_id);
        ids.and_then(|ids| serde_json::from_value(ids).ok())
            .unwrap_or_default()
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_project_scope(&self, environment_id: &str, ids: &[String]) -> io::Result<()> {
        let _lock = self.hold_choices()?;
        let mut all = self.scopes();
        if ids.is_empty() {
            if all.remove(environment_id).is_none() {
                return Ok(());
            }
        } else {
            all.insert(environment_id.to_owned(), json!(ids));
        }
        let file = self.folder().join(SCOPE);
        if all.is_empty() {
            return std::fs::remove_file(file);
        }
        self.put_file(SCOPE, talia_json::stringify(&Value::Object(all)).as_bytes())
    }

    fn scopes(&self) -> Map<String, Value> {
        let kept = std::fs::read(self.folder().join(SCOPE)).ok();
        kept.and_then(|kept| serde_json::from_slice(&kept).ok())
            .unwrap_or_default()
    }
}

/// What the field holds, as it is sent: without the space around it, and cut.
#[must_use]
pub fn normalize(query: &str) -> String {
    let query = query.trim();
    let mut units = 0;
    let end = query.char_indices().find(|(_, letter)| {
        units += letter.len_utf16();
        units > QUERY_MAX
    });
    match end {
        Some((end, _)) => query[..end].trim_end().to_owned(),
        None => query.to_owned(),
    }
}

/// The words of a query as message search counts them (`messageSearchTokens`).
struct Tokens {
    /// Three letters or more, or two of Chinese, Japanese or Korean: each has to match.
    long: Vec<String>,
    /// The query is in double quotes: only its words together match.
    exact: bool,
}

fn is_quote(letter: char) -> bool {
    matches!(letter, '"' | '“' | '”')
}

fn unwrap_quotes(query: &str) -> (&str, bool) {
    let query = query.trim();
    let quoted =
        query.chars().count() > 2 && query.starts_with(is_quote) && query.ends_with(is_quote);
    if !quoted {
        return (query, false);
    }
    let mut inner = query.chars();
    inner.next();
    inner.next_back();
    (inner.as_str(), true)
}

fn is_cjk(letter: char) -> bool {
    matches!(letter, '\u{1100}'..='\u{11ff}' | '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}'
        | '\u{ac00}'..='\u{d7af}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}')
}

/// A letter as searching compares it: without case, and with a straight apostrophe.
fn fold_letter(letter: char) -> char {
    let letter = match letter {
        '‘' | '’' => '\'',
        other => other,
    };
    let mut lower = letter.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(lower), None) => lower,
        _ => letter,
    }
}

/// Without case, with single spaces.
#[must_use]
pub fn fold(text: &str) -> String {
    let words: Vec<String> = text
        .split_whitespace()
        .map(|word| word.chars().map(fold_letter).collect())
        .collect();
    words.join(" ")
}

fn tokens(query: &str) -> Tokens {
    let (inner, exact) = unwrap_quotes(query);
    let long = fold(inner)
        .split(' ')
        .filter(|word| {
            let letters = word.chars().count();
            letters >= 3 || letters == 2 && word.chars().any(is_cjk)
        })
        .map(str::to_owned)
        .collect();
    Tokens { long, exact }
}

/// The server has something to look for in messages: a word long enough.
#[must_use]
pub fn searches_messages(query: &str) -> bool {
    !tokens(query).long.is_empty()
}

/// The request. `projects` limits the hits to these; none means every project.
#[must_use]
pub fn call(query: &str, projects: &[String]) -> Call {
    let mut payload = json!({ "query": query });
    if !projects.is_empty() {
        payload["projectIds"] = json!(projects);
    }
    Call::read(METHOD, payload)
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Match {
    pub thread_id: String,
    /// `user` or `assistant`.
    source: String,
    pub snippet: String,
    message_created_at: Option<String>,
    /// How well the message matches; older servers omit it.
    quality: Option<f64>,
    /// How many of the thread's newest messages match; older servers omit it.
    hits: Option<u32>,
    /// The message the snippet is from; older servers omit it.
    pub message_id: Option<String>,
}

impl Match {
    #[must_use]
    pub fn from_user(&self) -> bool {
        self.source == "user"
    }

    /// How well it matches, how many messages of the thread do, and when this one was written.
    #[must_use]
    pub fn quality(&self) -> f64 {
        self.quality.unwrap_or(1.0)
    }

    #[must_use]
    pub fn count(&self) -> usize {
        usize::try_from(self.hits.unwrap_or(1)).unwrap_or(usize::MAX)
    }

    #[must_use]
    pub fn created_at(&self) -> Option<&str> {
        self.message_created_at.as_deref()
    }

    /// Whole words written together before word starts before the rest (`rankMessageMatches`).
    fn tier(&self) -> u8 {
        match self.quality.unwrap_or(1.0) {
            quality if quality >= 1.25 => 2,
            quality if quality >= 0.8 => 1,
            _ => 0,
        }
    }

    fn score(&self) -> f64 {
        let weight = 1.0 + (1.0 + f64::from(self.hits.unwrap_or(1))).log2();
        if self.from_user() {
            weight * 1.35
        } else {
            weight
        }
    }
}

/// The matches of an answer in the order they are listed, each thread once. What cannot be read is
/// left out.
#[must_use]
pub fn matches(answer: &Value) -> Vec<Match> {
    let mut found: Vec<Match> = answer["matches"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|one| Match::deserialize(one).ok())
        .collect();
    found.sort_by(|a, b| {
        b.tier()
            .cmp(&a.tier())
            .then(
                b.quality
                    .unwrap_or(1.0)
                    .total_cmp(&a.quality.unwrap_or(1.0)),
            )
            .then(b.score().total_cmp(&a.score()))
            .then(b.message_created_at.cmp(&a.message_created_at))
    });
    let mut seen = std::collections::HashSet::new();
    found.retain(|one| seen.insert(one.thread_id.clone()));
    found
}

/// Where `needle` stands in `hay`, not overlapping.
fn places(hay: &[char], needle: &[char]) -> Vec<usize> {
    let mut found = Vec::new();
    let mut at = 0;
    while !needle.is_empty() && at + needle.len() <= hay.len() {
        if hay[at..at + needle.len()] == *needle {
            found.push(at);
            at += needle.len();
        } else {
            at += 1;
        }
    }
    found
}

/// The bytes of `text` to mark for `query` (`findSearchTokenRanges`), in order and apart. A word of
/// under four letters marks only where a word starts.
#[must_use]
pub fn highlight(text: &str, query: &str) -> Vec<Range<usize>> {
    let Tokens { long, exact } = tokens(query);
    let letters: Vec<(usize, char)> = text.char_indices().collect();
    let folded: Vec<char> = letters.iter().map(|(_, c)| fold_letter(*c)).collect();
    let byte = |at: usize| letters.get(at).map_or(text.len(), |(byte, _)| *byte);
    let starts_word = |at: usize| at == 0 || !folded[at - 1].is_alphanumeric();
    let words = if exact {
        vec![fold(unwrap_quotes(query).0)]
    } else {
        long
    };
    let mut found: Vec<Range<usize>> = Vec::new();
    for word in &words {
        let needle: Vec<char> = word.chars().collect();
        let short = needle.len() < 4 && needle.first().is_some_and(|c| c.is_alphanumeric());
        for at in places(&folded, &needle) {
            if !short || starts_word(at) {
                found.push(byte(at)..byte(at + needle.len()));
            }
        }
    }
    found.sort_by_key(|range| range.start);
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(found.len());
    for range in found {
        match merged.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    merged
}

/// The threads whose title, branch or project holds every word of the query, the best first. The
/// web app ranks by a finer score; here a title that starts with the query stands before one that
/// holds it, then one that holds all its words, then the rest, and the newest first among equals.
#[must_use]
pub fn titles(threads: &[Arc<ThreadRow>], query: &str) -> Vec<Arc<ThreadRow>> {
    let (inner, exact) = unwrap_quotes(query);
    let phrase = fold(inner);
    if phrase.is_empty() {
        return Vec::new();
    }
    let words: Vec<&str> = if exact {
        vec![phrase.as_str()]
    } else {
        phrase.split(' ').collect()
    };
    let mut ranked: Vec<(u8, &Arc<ThreadRow>)> = threads
        .iter()
        .filter_map(|thread| {
            let title = fold(&thread.title);
            let rest = [
                title.as_str(),
                &fold(thread.branch.as_deref().unwrap_or_default()),
                &fold(&thread.project),
            ];
            let found = words
                .iter()
                .all(|word| rest.iter().any(|field| field.contains(word)));
            found.then(|| {
                let place = if title.starts_with(&phrase) {
                    0
                } else if title.contains(&phrase) {
                    1
                } else if words.iter().all(|word| title.contains(word)) {
                    2
                } else {
                    3
                };
                (place, thread)
            })
        })
        .collect();
    ranked.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.at.cmp(&a.1.at)));
    let ranked = ranked.into_iter().take(TITLE_LIMIT);
    ranked.map(|(_, thread)| Arc::clone(thread)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::ThreadState;

    #[test]
    fn messages_need_a_word_of_three_letters() {
        assert!(!searches_messages("ab cd"));
        assert!(searches_messages("ab lamp"));
        assert!(searches_messages("灯台"));
        assert!(!searches_messages("\"ab\""));
    }

    #[test]
    fn a_query_is_trimmed_and_cut_at_200_units() {
        assert_eq!(normalize("  lamp "), "lamp");
        let long = "ü".repeat(199) + "😀x";
        assert_eq!(normalize(&long), "ü".repeat(199));
    }

    #[test]
    fn the_request_names_the_projects_only_when_there_are_some() {
        assert_eq!(call("lamp", &[]).payload, json!({"query": "lamp"}));
        assert_eq!(
            call("lamp", &["p1".into()]).payload,
            json!({"query": "lamp", "projectIds": ["p1"]})
        );
    }

    #[test]
    fn matches_are_ranked_and_each_thread_is_listed_once() {
        let one = |thread: &str, source: &str, quality: f64, hits: u32| {
            json!({"threadId": thread, "projectId": "p", "source": source, "snippet": "s",
                "messageCreatedAt": null, "quality": quality, "hits": hits, "messageId": "m"})
        };
        let answer = json!({"matches": [
            one("inside", "user", 0.3, 9),
            one("whole", "assistant", 1.0, 1),
            one("together", "assistant", 1.25, 1),
            one("often", "assistant", 1.0, 5),
            one("often", "assistant", 0.3, 5),
            {"threadId": "broken"},
        ]});
        let order: Vec<String> = matches(&answer)
            .into_iter()
            .map(|one| one.thread_id)
            .collect();
        assert_eq!(order, ["together", "often", "whole", "inside"]);
    }

    fn marked<'a>(text: &'a str, query: &str) -> Vec<&'a str> {
        let ranges = highlight(text, query);
        ranges.into_iter().map(|range| &text[range]).collect()
    }

    #[test]
    fn the_searched_words_are_marked() {
        assert_eq!(
            marked("The Lamp is lit, lamps too", "lamp"),
            ["Lamp", "lamp"]
        );
        // Under four letters only at the start of a word.
        assert_eq!(marked("Lit the split lit", "lit"), ["Lit", "lit"]);
        assert_eq!(marked("errorerror", "error"), ["errorerror"]);
        assert_eq!(marked("Über die Brücke", "über brücke"), ["Über", "Brücke"]);
        assert_eq!(marked("it’s the keeper", "it's"), ["it’s"]);
        assert_eq!(
            marked("light the lamp, the light", "\"the lamp\""),
            ["the lamp"]
        );
        assert!(marked("anything", "ab").is_empty());
    }

    #[test]
    fn the_filter_is_kept_for_the_next_start() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("talia"));
        assert!(store.project_scope("a").is_empty());
        store
            .keep_project_scope("a", &["p1".into(), "p2".into()])
            .expect("kept");
        store.keep_project_scope("b", &["p3".into()]).expect("kept");
        assert_eq!(store.project_scope("a"), ["p1", "p2"]);
        assert_eq!(store.project_scope("b"), ["p3"]);
        store.keep_project_scope("b", &[]).expect("kept");
        assert_eq!(store.project_scope("a"), ["p1", "p2"]);
        assert!(store.project_scope("b").is_empty());
        store.remove("a").expect("removed");
        assert!(store.project_scope("a").is_empty());
    }

    #[test]
    fn titles_that_start_with_the_query_come_first() {
        let row = |id: &str, title: &str, at| {
            Arc::new(ThreadRow::sample(
                id,
                title,
                "Harbour",
                ThreadState::Idle,
                at,
            ))
        };
        let threads = [
            row("1", "Paint the lamp", 1),
            row("2", "Lamp log", 2),
            row("3", "Unrelated", 3),
            row("4", "Lamp oil", 4),
        ];
        let found = |query: &str| -> Vec<String> {
            titles(&threads, query)
                .iter()
                .map(|thread| thread.id.clone())
                .collect()
        };
        assert_eq!(found("lamp"), ["4", "2", "1"]);
        // The project counts as well.
        assert_eq!(found("harbour lamp"), ["4", "2", "1"]);
        assert!(found("\"log lamp\"").is_empty());
    }
}
