//! Getting around in a long thread: find in the thread (the server searches all of it), and the
//! overview of its messages at the side. After the web app's `chat/threadFind.ts`,
//! `chat/timelineMinimapItems.ts` and the minimap part of `chat/MessagesTimeline.logic.ts`.

use std::ops::Range;

use rune_markdown::{Event, Options, Parser, Tag, TagEnd};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client::Call;
use crate::quotes;

pub const FIND: &str = "orchestration.searchThread";
/// [`FIND`] with the first hit ahead of the count, from a server whose config says
/// `threadFindProgressive`.
pub const FIND_STREAM: &str = "orchestration.searchThreadStream";
/// How long the find field rests before the server is asked (`useDebouncedValue`).
pub const FIND_DEBOUNCE_MS: i64 = 100;
/// How long the thread changes before a shown find is asked again (`useThreadFind`).
pub const FIND_REFRESH_MS: i64 = 300;
/// The most the field takes, in UTF-16 units (`maxLength={200}`).
const QUERY_MAX: usize = 200;

/// Where find starts: this hit of this entry, counted from 0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Start {
    pub entry: String,
    pub occurrence: u64,
}

/// What the field holds, as it is searched.
#[must_use]
pub fn find_query(text: &str) -> String {
    let text = text.trim();
    let mut units = 0;
    let end = text.char_indices().find(|(_, letter)| {
        units += letter.len_utf16();
        units > QUERY_MAX
    });
    end.map_or(text, |(end, _)| text[..end].trim_end())
        .to_owned()
}

/// The request (`buildThreadFindInput`, for a server that knows the skills' names itself).
#[must_use]
pub fn find_call(
    thread: &str,
    query: &str,
    dark: bool,
    provider: Option<&str>,
    start: Option<&Start>,
    offset: i64,
) -> Call {
    let mut payload = json!({
        "threadId": thread,
        "query": query,
        "theme": if dark { "dark" } else { "light" },
        "noneSelectedLabel": "None selected",
    });
    if let Some(start) = start {
        payload["start"] = json!({"entryId": start.entry, "occurrence": start.occurrence});
    }
    if offset != 0 {
        payload["offset"] = json!(offset);
    }
    if let Some(provider) = provider {
        payload["providerInstanceId"] = json!(provider);
    }
    Call::read(FIND, payload)
}

/// One hit: the message (or plan, or card) and which of its hits.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hit {
    #[serde(rename = "entryId")]
    pub entry: String,
    pub occurrence: u64,
}

/// An entry with hits, near the one that is shown.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    #[serde(rename = "entryId")]
    pub entry: String,
    pub count: u64,
    pub start_index: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    pub total_matches: u64,
    pub active_index: u64,
    #[serde(rename = "match")]
    pub hit: Option<Hit>,
    #[serde(default)]
    pub navigation: Vec<Listed>,
    /// `false` when only the hit is known yet: the numbers then say nothing.
    #[serde(default)]
    pub complete: Option<bool>,
}

/// The server's answer; none when it is not one.
#[must_use]
pub fn found(answer: &Value) -> Option<Found> {
    Found::deserialize(answer).ok()
}

/// The hit after or before (`stepThreadFindIndex`).
#[must_use]
pub fn step_index(index: u64, total: u64, delta: i64) -> u64 {
    if total == 0 {
        return 0;
    }
    let index = i128::from(index.min(total - 1));
    let at = (index + i128::from(delta)).rem_euclid(i128::from(total));
    u64::try_from(at).unwrap_or_default()
}

/// The counter beside the field (`formatThreadFindCount`).
#[must_use]
pub fn count_label(index: u64, total: u64) -> String {
    if total == 0 {
        "0/0".to_owned()
    } else {
        format!("{}/{total}", index.min(total - 1) + 1)
    }
}

impl Found {
    /// The hit at `index`, when the answer lists the entry it is in: stepping there needs no
    /// request.
    #[must_use]
    pub fn listed(&self, index: u64) -> Option<Hit> {
        let entry = (self.navigation.iter())
            .find(|one| index >= one.start_index && index < one.start_index + one.count)?;
        Some(Hit {
            entry: entry.entry.clone(),
            occurrence: index - entry.start_index,
        })
    }
}

/// Without case, with straight quotes: how find compares a letter (`foldThreadSearchCase`).
fn fold(letter: char) -> char {
    match letter {
        'ς' => 'σ',
        '‘' | '’' => '\'',
        '“' | '”' => '"',
        'İ' => 'i',
        other => {
            let mut lower = other.to_lowercase();
            match (lower.next(), lower.next()) {
                (Some(lower), None) => lower,
                _ => other,
            }
        }
    }
}

/// Where `query` stands in `text`, as byte ranges, to be marked: without case, and a space of the
/// query stands for any run of space.
#[must_use]
pub fn occurrences(text: &str, query: &str) -> Vec<Range<usize>> {
    let words: Vec<Vec<char>> = (query.split_whitespace())
        .map(|word| word.chars().map(fold).collect())
        .collect();
    let mut found = Vec::new();
    if words.is_empty() {
        return found;
    }
    let letters: Vec<(usize, char)> = (text.char_indices())
        .map(|(at, letter)| (at, fold(letter)))
        .collect();
    let mut from = 0;
    while from < letters.len() {
        match at_place(&letters[from..], &words) {
            Some(length) => {
                let end = (letters.get(from + length)).map_or(text.len(), |&(at, _)| at);
                found.push(letters[from].0..end);
                from += length;
            }
            None => from += 1,
        }
    }
    found
}

/// How many letters the words take at the start of `letters`.
fn at_place(letters: &[(usize, char)], words: &[Vec<char>]) -> Option<usize> {
    let mut at = 0;
    for (number, word) in words.iter().enumerate() {
        if number > 0 {
            let space = (letters[at..].iter())
                .take_while(|(_, letter)| letter.is_whitespace())
                .count();
            if space == 0 {
                return None;
            }
            at += space;
        }
        for &wanted in word {
            if letters.get(at).is_none_or(|&(_, letter)| letter != wanted) {
                return None;
            }
            at += 1;
        }
    }
    Some(at)
}

/// The space between two marks of the overview, and the fewest messages it is drawn for.
pub const MARK_SPACING: f32 = 8.0;
pub const OVERVIEW_MIN: usize = 2;
/// Marks closer than this merge into one (`TIMELINE_MINIMAP_MIN_MARK_SPACING`).
const MARK_LEAST: f32 = 5.0;
/// What the overview leaves of the conversation's height above and below (`14.75rem`, `4rem`).
const AROUND: f32 = 236.0;
const LEAST_HEIGHT: f32 = 64.0;
/// How far below the top a message stands that was gone to (`TIMELINE_MINIMAP_TARGET_OFFSET`).
pub const TARGET_OFFSET: f32 = 24.0;

/// How tall the overview of `items` messages is in a conversation `height` points tall.
#[must_use]
pub fn overview_height(items: usize, height: f32) -> f32 {
    let natural = (items.saturating_sub(1) as f32 * MARK_SPACING).max(1.0);
    natural.min((height - AROUND).max(LEAST_HEIGHT))
}

/// The marks that fit; past that, neighbouring messages share one.
#[must_use]
pub fn mark_count(items: usize, height: f32) -> usize {
    if height <= 0.0 {
        return items;
    }
    let fit = (height / MARK_LEAST).floor() as usize + 1;
    items.min(fit.max(2))
}

/// The mark nearest a message's own place.
#[must_use]
pub fn mark_index(item: usize, items: usize, marks: usize) -> usize {
    if marks >= items || items < 2 {
        return item;
    }
    ((item as f64 / (items - 1) as f64) * (marks - 1) as f64).round() as usize
}

/// The message under the pointer, `y` points below the top of the overview.
#[must_use]
pub fn index_at(items: usize, height: f32, y: f32) -> Option<usize> {
    if items == 0 || height <= 0.0 {
        return None;
    }
    let progress = (y / height).clamp(0.0, 1.0);
    Some(((progress * (items - 1) as f32).round() as usize).min(items - 1))
}

/// Which message's turn is being read (`resolveTimelineMinimapCurrentIndex`): the first one in
/// sight, else the one above it. `rows` are the rows of the messages, in order; `seen` the rows in
/// sight.
#[must_use]
pub fn current_index(seen: &Range<usize>, rows: &[usize]) -> Option<usize> {
    if seen.is_empty() || rows.is_empty() {
        return None;
    }
    let first = rows.partition_point(|&row| row < seen.start);
    match rows.get(first) {
        Some(&row) if row < seen.end => Some(first),
        _ => first.checked_sub(1),
    }
}

/// Whether part of the turn that begins at `row` is in sight (`isTimelineMinimapTurnVisible`).
#[must_use]
pub fn turn_in_sight(row: usize, next: Option<usize>, seen: &Range<usize>) -> bool {
    !seen.is_empty() && row < seen.end && next.is_none_or(|next| next > seen.start)
}

/// The turns of which part is in sight, by their first rows, which go up: those for which
/// [`turn_in_sight`] holds, without a look at every one.
#[must_use]
pub fn turns_in_sight(turns: &[usize], seen: &Range<usize>) -> Range<usize> {
    if seen.is_empty() {
        return 0..0;
    }
    let begun = turns.partition_point(|&row| row <= seen.start);
    begun.saturating_sub(1)..turns.partition_point(|&row| row < seen.end)
}

/// The longest preview, in letters (`1_500`).
const PREVIEW_MAX: usize = 1_500;

/// Markdown as one line of the words it shows, without markup or link targets; none when there
/// are no words.
#[must_use]
pub fn preview(markdown: &str) -> Option<String> {
    previewed(markdown, false)
}

fn previewed(markdown: &str, tags: bool) -> Option<String> {
    let cut = markdown.char_indices().nth(PREVIEW_MAX);
    let markdown = cut.map_or(markdown, |(end, _)| &markdown[..end]);
    Some(words_of(markdown, tags)).filter(|line| !line.is_empty())
}

/// The words Markdown shows, on one line (`markdownPlainText`). A tag is no word of an answer, as in
/// the web app; the words of a question are [`crate::question_words`].
#[must_use]
pub fn plain_text(markdown: &str) -> String {
    words_of(markdown, false)
}

/// `tags`: a tag is its letters (`escapeHtml`).
fn words_of(markdown: &str, tags: bool) -> String {
    let options = Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        // A callout's marker shows as its label, not as words.
        | Options::ENABLE_GFM;
    let mut words = String::new();
    for event in Parser::new_ext(markdown, options) {
        match event {
            Event::Start(Tag::Paragraph) => words.push(' '),
            Event::Text(text) | Event::Code(text) => words.push_str(&text),
            Event::Html(text) | Event::InlineHtml(text) if tags => words.push_str(&text),
            Event::TaskListMarker(done) => words.push_str(if done { " [x] " } else { " [ ] " }),
            Event::SoftBreak
            | Event::HardBreak
            | Event::End(
                TagEnd::Paragraph
                | TagEnd::Heading(_)
                | TagEnd::Item
                | TagEnd::TableCell
                | TagEnd::CodeBlock
                | TagEnd::BlockQuote(_),
            ) => words.push(' '),
            _ => {}
        }
    }
    words.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A user's message in the overview: quotes and chips as their words, then as one line.
#[must_use]
pub fn user_preview(text: &str) -> Option<String> {
    let mut plain = quotes::plain(text);
    // From the end, so that the places of the others stay.
    let chips: Vec<(Range<usize>, String)> = quotes::context_links(&plain)
        .iter()
        .map(|link| (link.range.clone(), link.name()))
        .collect();
    for (range, name) in chips.into_iter().rev() {
        plain.replace_range(range, &name);
    }
    previewed(&single_tildes_kept(&plain), true)
}

/// A lone `~` is a tilde in what a user writes (`singleTilde: false`), not the start of struck
/// text.
fn single_tildes_kept(markdown: &str) -> String {
    let mut out = String::with_capacity(markdown.len());
    let mut last = None;
    let mut letters = markdown.chars().peekable();
    // In code a backslash would show.
    let mut code = false;
    while let Some(letter) = letters.next() {
        code ^= letter == '`';
        let alone = last != Some('~') && letters.peek() != Some(&'~') && last != Some('\\');
        if letter == '~' && alone && !code {
            out.push('\\');
        }
        out.push(letter);
        last = Some(letter);
    }
    out
}

#[cfg(test)]
mod tests;
