//! What the search field of the pull requests page says: words, and qualifiers as GitHub writes
//! them (`label:`, `author:`, `draft:`, `review:`, `checks:`). The web app's `pullRequestQuery.ts`.

use serde::{Deserialize, Serialize};

use crate::find::fold;

const MAX_VALUES: usize = 10;
/// The longest text or value, counted as the web app counts (UTF-16).
const MAX_TEXT: usize = 200;

/// The filters a list request carries (`PullRequestListFilters`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Filters {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checks: Option<String>,
    /// Every group must hold; any name of a group suffices.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<Vec<String>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub excluded_labels: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Parsed {
    /// The words that are searched.
    pub text: String,
    pub filters: Filters,
    /// An author was typed. With no `filters.author`, two different ones were.
    pub names_author: bool,
}

/// The first `limit` UTF-16 units, never half a character, without space at the ends.
#[must_use]
pub fn bounded(value: &str, limit: usize) -> &str {
    let mut units = 0;
    for (at, letter) in value.char_indices() {
        units += letter.len_utf16();
        if units > limit {
            return value[..at].trim();
        }
    }
    value.trim()
}

/// Where the quote that opens at `open` closes. `\"` is a quote in the text, unless a space, a
/// comma or the end follows it.
fn closing_quote(letters: &[char], open: usize) -> Option<usize> {
    let mut at = open + 1;
    // The last escaped quote, which closes after a literal `\` when nothing else does.
    let mut escaped = None;
    while let Some(&letter) = letters.get(at) {
        match letter {
            '"' => return Some(at),
            '\\' if letters.get(at + 1) == Some(&'"')
                && letters
                    .get(at + 2)
                    .is_some_and(|next| !next.is_whitespace() && *next != ',') =>
            {
                escaped = Some(at + 1);
                at += 2;
            }
            _ => at += 1,
        }
    }
    escaped
}

/// The runs of characters and quoted texts that no `stop` breaks, with where they begin and end.
fn spans(letters: &[char], stop: impl Fn(char) -> bool) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut at = 0;
    let mut from = None;
    while at < letters.len() {
        let letter = letters[at];
        let next = if letter == '"' {
            closing_quote(letters, at).map(|end| end + 1)
        } else {
            (!stop(letter)).then(|| at + 1)
        };
        match next {
            Some(next) => {
                from.get_or_insert(at);
                at = next;
            }
            None => {
                if let Some(from) = from.take() {
                    spans.push((from, at));
                }
                at += 1;
            }
        }
    }
    if let Some(from) = from {
        spans.push((from, at));
    }
    spans
}

fn tokens(raw: &str) -> Vec<String> {
    let letters: Vec<char> = raw.chars().collect();
    let spans = spans(&letters, char::is_whitespace).into_iter();
    spans
        .map(|(from, to)| letters[from..to].iter().collect())
        .collect()
}

/// The value without its quotes.
fn unquoted(raw: &str) -> String {
    let letters: Vec<char> = raw.chars().collect();
    let mut out = String::new();
    let mut at = 0;
    while at < letters.len() {
        if letters[at] != '"' {
            out.push(letters[at]);
            at += 1;
        } else if let Some(end) = closing_quote(&letters, at) {
            let inner: String = letters[at + 1..end].iter().collect();
            out.push_str(&inner.replace("\\\"", "\""));
            at = end + 1;
        } else {
            at += 1;
        }
    }
    out.trim().to_owned()
}

fn list(raw: &str) -> Vec<String> {
    let letters: Vec<char> = raw.chars().collect();
    let parts = spans(&letters, |letter| letter == ',').into_iter();
    let parts = parts.map(|(from, to)| unquoted(&letters[from..to].iter().collect::<String>()));
    parts.filter(|part| !part.is_empty()).collect()
}

fn label_key(name: &str) -> String {
    name.trim().to_lowercase()
}

fn group_key(group: &[String]) -> Vec<String> {
    let mut keys: Vec<String> = group.iter().map(|name| label_key(name)).collect();
    keys.sort();
    keys.dedup();
    keys
}

fn unique<T, K: PartialEq>(values: impl IntoIterator<Item = T>, key: impl Fn(&T) -> K) -> Vec<T> {
    let mut kept: Vec<(K, T)> = Vec::new();
    for value in values {
        let of = key(&value);
        if !kept.iter().any(|(held, _)| *held == of) {
            kept.push((of, value));
        }
    }
    kept.into_iter().map(|(_, value)| value).collect()
}

fn names(names: Vec<String>) -> Vec<String> {
    let bounded = names.iter().map(|name| bounded(name, MAX_TEXT).to_owned());
    let mut names = unique(bounded.filter(|name| !name.is_empty()), |name| {
        label_key(name)
    });
    names.truncate(MAX_VALUES);
    names
}

/// `-label:x` as `(true, "label", "x")`.
fn qualifier(token: &str) -> Option<(bool, &str, &str)> {
    let (negated, rest) = match token.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, token),
    };
    let (key, value) = rest.split_once(':')?;
    let named = key.starts_with(|first: char| first.is_ascii_alphabetic())
        && key
            .chars()
            .all(|letter| letter.is_ascii_alphanumeric() || letter == '_' || letter == '-');
    named.then_some((negated, key, value))
}

/// GitHub's own qualifiers that the list cannot apply.
const IGNORED: &str = "archived assignee base closed commenter comments created head in \
    interactions involves language linked mentions merged milestone no org project reactions repo \
    review-involves review-requested reviewed-by sort state team team-review-requested \
    team-review-requested-user updated user user-review-requested";

/// `me` and `@me` both name the viewer; logins are compared without case.
fn author_key(login: &str) -> String {
    let lower = login.to_lowercase();
    if lower == "@me" {
        "me".to_owned()
    } else {
        lower
    }
}

/// The `@` before a login that is not `@me`.
fn login(value: &str) -> &str {
    let Some(rest) = value.strip_prefix('@') else {
        return value;
    };
    let named = rest.starts_with(|first: char| first != '@' && !first.is_whitespace());
    if named && !rest.eq_ignore_ascii_case("me") {
        rest
    } else {
        value
    }
}

/// A path as Windows writes it, which is no label.
fn drive_path(token: &str) -> bool {
    let mut letters = token.chars();
    letters
        .next()
        .is_some_and(|drive| drive.is_ascii_alphabetic())
        && letters.next() == Some(':')
        && letters.next() == Some('\\')
}

enum Taken {
    Yes,
    /// The token is words to search.
    No,
}

#[derive(Default)]
struct Reading {
    parsed: Parsed,
    /// Two different logins were named.
    authors_differ: bool,
}

impl Reading {
    fn take(&mut self, token: &str) -> Taken {
        let Some((negated, key, raw)) = qualifier(token) else {
            return Taken::No;
        };
        let value = unquoted(raw);
        if value.is_empty() {
            return Taken::No;
        }
        let filters = &mut self.parsed.filters;
        let lower = value.to_lowercase();
        match key.to_lowercase().as_str() {
            "label" => {
                let named = names(list(raw));
                if named.is_empty() {
                    return Taken::No;
                }
                if negated {
                    filters.excluded_labels.extend(named);
                } else {
                    filters.labels.push(named);
                }
            }
            "author" if !negated => {
                let login = bounded(login(&value), MAX_TEXT).to_owned();
                self.parsed.names_author = true;
                match &filters.author {
                    Some(held) if author_key(held) != author_key(&login) => {
                        self.authors_differ = true;
                    }
                    Some(_) => {}
                    None => filters.author = Some(login),
                }
            }
            "author" => {}
            "draft" => {
                if lower != "true" && lower != "false" {
                    return Taken::No;
                }
                let only = (lower == "true") != negated;
                filters.draft = Some(if only { "only" } else { "hide" }.to_owned());
            }
            "review" => {
                let review = match lower.as_str() {
                    "approved" => "approved",
                    "changes_requested" | "changes-requested" => "changes-requested",
                    "required" | "review-required" => "review-required",
                    "none" => "none",
                    _ => return Taken::No,
                };
                // The list has no "not" for this, so a negated one is dropped, not searched.
                if !negated {
                    filters.review = Some(review.to_owned());
                }
            }
            key @ ("status" | "checks") => {
                if key == "status" && lower == "pending" {
                    return Taken::Yes;
                }
                let checks = match lower.as_str() {
                    "success" | "passing" => "passing",
                    "failure" | "failing" => "failing",
                    _ => return Taken::No,
                };
                if !negated {
                    filters.checks = Some(checks.to_owned());
                }
            }
            "is" => {
                if lower == "draft" {
                    filters.draft = Some(if negated { "hide" } else { "only" }.to_owned());
                }
            }
            other => return self.namespaced(token, other),
        }
        Taken::Yes
    }

    /// Any other `name:value` is a label of that namespace.
    fn namespaced(&mut self, token: &str, lower_key: &str) -> Taken {
        let Some((negated, key, raw)) = qualifier(token) else {
            return Taken::No;
        };
        let value = unquoted(raw);
        if IGNORED.split_whitespace().any(|one| one == lower_key)
            || (!negated && lower_key == "type" && value.to_lowercase() == "pr")
        {
            return Taken::Yes;
        }
        if value.starts_with('/') || drive_path(token) {
            return Taken::No;
        }
        let namespace = format!("{key}:");
        let listed = list(&format!("{namespace}{raw}")).into_iter().enumerate();
        let listed = listed.filter_map(|(index, name)| {
            let whole = if index == 0 || name.contains(':') {
                name
            } else {
                format!("{namespace}{name}")
            };
            (index > 0 || whole != namespace).then_some(whole)
        });
        let named = names(listed.collect());
        if named.is_empty() {
            return Taken::No;
        }
        let filters = &mut self.parsed.filters;
        if negated {
            filters.excluded_labels.extend(named);
        } else {
            filters.labels.push(named);
        }
        Taken::Yes
    }
}

/// Parts the search into the words and the filters it names.
#[must_use]
pub fn parse(raw: &str) -> Parsed {
    let mut reading = Reading::default();
    let mut words = Vec::new();
    for token in tokens(raw) {
        if matches!(reading.take(&token), Taken::Yes) {
            continue;
        }
        // Hosts search the text as words or quote it whole, so a phrase's quotes would be searched.
        let letters: Vec<char> = token.chars().collect();
        let phrase = letters.first() == Some(&'"')
            && letters.len() > 1
            && closing_quote(&letters, 0) == Some(letters.len() - 1);
        let word = if phrase {
            unquoted(&token)
        } else {
            token.clone()
        };
        if !word.is_empty() {
            words.push(word);
        }
    }
    let mut parsed = reading.parsed;
    if reading.authors_differ {
        parsed.filters.author = None;
    }
    parsed.text = bounded(&words.join(" "), MAX_TEXT).to_owned();
    let filters = &mut parsed.filters;
    filters.labels = unique(std::mem::take(&mut filters.labels), |group| {
        group_key(group)
    });
    filters.labels.truncate(MAX_VALUES);
    filters.excluded_labels = unique(std::mem::take(&mut filters.excluded_labels), |name| {
        label_key(name)
    });
    filters.excluded_labels.truncate(MAX_VALUES);
    parsed
}

/// The menu's filters with the typed ones over them; label groups of both hold.
#[must_use]
pub fn combine(menu: &Filters, typed: &Parsed) -> Filters {
    let over = &typed.filters;
    let labels = menu.labels.iter().chain(&over.labels).cloned();
    let excluded = menu.excluded_labels.iter().chain(&over.excluded_labels);
    Filters {
        draft: over.draft.clone().or_else(|| menu.draft.clone()),
        review: over.review.clone().or_else(|| menu.review.clone()),
        checks: over.checks.clone().or_else(|| menu.checks.clone()),
        author: if typed.names_author {
            over.author.clone()
        } else {
            menu.author.clone()
        },
        labels: unique(labels, |group| group_key(group)),
        excluded_labels: unique(excluded.cloned(), |name| label_key(name)),
    }
}

impl Filters {
    /// As many label groups as a request carries.
    #[must_use]
    pub fn bounded(mut self) -> Self {
        self.labels.truncate(MAX_VALUES);
        self.excluded_labels.truncate(MAX_VALUES);
        self
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// What the menu shows: a typed qualifier stands in place of its own value.
#[must_use]
pub fn shown_in_menu(typed: &Parsed, menu: &Filters) -> Filters {
    let author = if typed.names_author {
        typed.filters.author.clone()
    } else {
        menu.author.clone()
    };
    Filters {
        author: author.map(|author| {
            if author_key(&author) == "me" {
                "me".to_owned()
            } else {
                author
            }
        }),
        draft: typed.filters.draft.clone().or_else(|| menu.draft.clone()),
        review: typed.filters.review.clone().or_else(|| menu.review.clone()),
        checks: typed.filters.checks.clone().or_else(|| menu.checks.clone()),
        ..menu.clone()
    }
}

/// Picking another value in the menu takes the matching qualifier out of the search, which would
/// otherwise go on outranking it. Returns the search and the menu's filters.
#[must_use]
pub fn apply_change(query: &str, menu: &Filters, next: &Filters, reset: bool) -> (String, Filters) {
    let shown = shown_in_menu(&parse(query), menu);
    let author = |filters: &Filters| {
        let author = filters.author.as_deref();
        author.map(|author| {
            if author_key(author) == "me" {
                "me".to_owned()
            } else {
                author.to_owned()
            }
        })
    };
    let changed = [
        reset || author(next) != shown.author,
        reset || next.draft != shown.draft,
        reset || next.review != shown.review,
        reset || next.checks != shown.checks,
    ];
    let removes = |token: &str| {
        let parsed = parse(token);
        let named = [
            parsed.filters.author.is_some(),
            parsed.filters.draft.is_some(),
            parsed.filters.review.is_some(),
            parsed.filters.checks.is_some(),
        ];
        changed.iter().zip(named).any(|(&is, named)| is && named)
    };
    let letters: Vec<char> = query.chars().collect();
    let cuts: Vec<(usize, usize)> = { spans(&letters, char::is_whitespace).into_iter() }
        .filter(|&(from, to)| removes(&letters[from..to].iter().collect::<String>()))
        .collect();
    let mut left = letters;
    for &(from, to) in cuts.iter().rev() {
        let rest = left.split_off(to);
        left.truncate(from);
        left.extend(rest.into_iter().skip_while(|letter| letter.is_whitespace()));
    }
    let mut query: String = left.into_iter().collect();
    if !cuts.is_empty() {
        query = query.trim().to_owned();
    }
    let pick = |is: bool, next: &Option<String>, held: &Option<String>| {
        if is { next.clone() } else { held.clone() }
    };
    let filters = Filters {
        author: pick(changed[0], &next.author, &menu.author),
        draft: pick(changed[1], &next.draft, &menu.draft),
        review: pick(changed[2], &next.review, &menu.review),
        checks: pick(changed[3], &next.checks, &menu.checks),
        ..next.clone()
    };
    (query, filters)
}

/// Whether every word of `query` is in one of the `fields`.
#[must_use]
pub fn holds_words(fields: &str, query: &str) -> bool {
    let haystack = fold(fields);
    fold(query)
        .split_whitespace()
        .all(|term| haystack.contains(term))
}
