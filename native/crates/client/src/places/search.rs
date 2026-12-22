//! How the web app ranks commands and skills against what was typed (`searchRanking.ts`,
//! `providerSkillSearch.ts`, `composerSlashCommandSearch.ts`). Smaller is better.

use super::{Command, Skill};

/// What [`score`] gives for each kind of match; none where that kind does not count.
#[derive(Clone, Copy)]
pub(super) struct Bases {
    pub exact: u64,
    pub prefix: u64,
    pub boundary: Option<u64>,
    pub includes: u64,
    pub fuzzy: Option<u64>,
    /// What a word starts after.
    pub markers: &'static str,
}

/// Lengths and places are counted as JavaScript counts them.
fn units(text: &str) -> u64 {
    text.encode_utf16().count() as u64
}

fn subsequence(value: &str, query: &str) -> Option<u64> {
    let mut wanted = query.chars().peekable();
    let (mut at, mut first, mut previous, mut gaps) = (0_u64, None, 0_u64, 0_u64);
    for c in value.chars() {
        let width = c.len_utf16() as u64;
        if wanted.peek() == Some(&c) {
            wanted.next();
            if first.is_some() {
                gaps += at - previous - 1;
            }
            first.get_or_insert(at);
            previous = at + width - 1;
            if wanted.peek().is_none() {
                let first = first.unwrap_or_default();
                let span = previous - first + 1 - units(query);
                let length = (units(value) - units(query)).min(64);
                return Some(first * 2 + gaps * 3 + span + length);
            }
        }
        at += width;
    }
    None
}

pub(super) fn score(value: &str, query: &str, bases: Bases) -> Option<u64> {
    if value.is_empty() || query.is_empty() {
        return None;
    }
    let penalty = units(value).saturating_sub(units(query)).min(64);
    if value == query {
        return Some(bases.exact);
    }
    if value.starts_with(query) {
        return Some(bases.prefix + penalty);
    }
    let mut matches = value.match_indices(query).map(|(at, _)| at).peekable();
    if let Some(&first) = matches.peek() {
        let boundary = bases.boundary.zip(matches.find(|at| {
            value[..*at]
                .chars()
                .next_back()
                .is_some_and(|c| bases.markers.contains(c))
        }));
        return Some(match boundary {
            Some((base, at)) => base + units(&value[..at]) * 2 + penalty,
            None => bases.includes + units(&value[..first]) * 2 + penalty,
        });
    }
    Some(bases.fuzzy? + subsequence(value, query)?)
}

const NAME: Bases = Bases {
    exact: 0,
    prefix: 2,
    boundary: Some(4),
    includes: 6,
    fuzzy: Some(100),
    markers: "-_/",
};

const WORDS: &str = " -_/";

const fn from(exact: u64, fuzzy: Option<u64>) -> Bases {
    Bases {
        exact,
        prefix: exact + 2,
        boundary: Some(exact + 4),
        includes: exact + 6,
        fuzzy,
        markers: WORDS,
    }
}

fn low(text: Option<&str>) -> String {
    text.unwrap_or_default().to_lowercase()
}

pub(super) fn skill_score(skill: &Skill, query: &str) -> Option<u64> {
    let query = query.to_lowercase();
    let label = Bases {
        exact: 1,
        prefix: 3,
        boundary: Some(5),
        includes: 7,
        fuzzy: Some(110),
        markers: WORDS,
    };
    let scope = Bases {
        boundary: None,
        includes: 44,
        ..from(40, None)
    };
    [
        score(&skill.name.to_lowercase(), &query, NAME),
        score(&skill.label().to_lowercase(), &query, label),
        score(&low(skill.short.as_deref()), &query, from(20, None)),
        score(&low(skill.description.as_deref()), &query, from(30, None)),
        score(&low(skill.scope.as_deref()), &query, scope),
    ]
    .into_iter()
    .flatten()
    .min()
}

/// Near enough to `localeCompare` for names: accents count only between equal letters.
fn collated(text: &str) -> (String, String) {
    let base = |c| match c {
        'à'..='å' => 'a',
        'ç' => 'c',
        'è'..='ë' => 'e',
        'ì'..='ï' => 'i',
        'ñ' => 'n',
        'ò'..='ö' | 'ø' => 'o',
        'ù'..='ü' => 'u',
        'ý' | 'ÿ' => 'y',
        c => c,
    };
    (text.chars().map(base).collect(), text.to_owned())
}

/// The skills of a `$` list: all, or those the query matches, the best first.
#[must_use]
pub fn skills<'a>(skills: &'a [Skill], query: &str) -> Vec<&'a Skill> {
    let mut seen = Vec::new();
    let offered = skills.iter().filter(|skill| {
        let name = skill.key();
        let new = skill.offered() && !seen.contains(&name);
        if new {
            seen.push(name);
        }
        new
    });
    let query = query.trim().trim_start_matches(['$', '€', '£', '¥']);
    if query.is_empty() {
        return offered.collect();
    }
    let mut ranked: Vec<_> = offered
        .filter_map(|skill| {
            let tie = format!("{}\0{}", skill.label().to_lowercase(), skill.name);
            Some((skill_score(skill, query)?, collated(&tie), skill))
        })
        .collect();
    ranked.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    ranked.into_iter().map(|(_, _, skill)| skill).collect()
}

/// One row of the `/` list before it is ranked.
pub(super) enum Entry<'a> {
    /// The app's own, such as `/model`.
    Own {
        name: &'static str,
        description: &'static str,
    },
    Command(&'a Command, String),
    Skill(&'a Skill, String),
}

fn entry_score(entry: &Entry<'_>, query: &str) -> Option<u64> {
    let (name, description) = match entry {
        Entry::Skill(skill, _) => {
            if query == "skill" {
                return Some(0);
            }
            let wanted = query.strip_prefix("skill:").unwrap_or(query);
            let found = if wanted.is_empty() {
                Some(0)
            } else {
                skill_score(skill, wanted)
            };
            return found.or_else(|| "skill".starts_with(query).then_some(u64::MAX));
        }
        Entry::Own { name, description } => ((*name).to_owned(), (*description).to_owned()),
        Entry::Command(command, description) => {
            (command.name.to_lowercase(), description.to_lowercase())
        }
    };
    [
        score(&name, query, NAME),
        score(&description.to_lowercase(), query, from(20, None)),
    ]
    .into_iter()
    .flatten()
    .min()
}

/// The `/` list for a query, the best first. Without a query it stays as it was.
pub(super) fn entries<'a>(all: Vec<Entry<'a>>, query: &str) -> Vec<Entry<'a>> {
    let query = query.trim().trim_start_matches('/').to_lowercase();
    if query.is_empty() {
        return all;
    }
    let mut ranked: Vec<_> = all
        .into_iter()
        .filter_map(|entry| {
            let tie = match &entry {
                Entry::Own { name, .. } => format!("0\0{name}"),
                Entry::Command(command, _) => format!("1\0{}", command.name),
                Entry::Skill(skill, _) => format!("2\0{}", skill.name),
            };
            Some((entry_score(&entry, &query)?, collated(&tie), entry))
        })
        .collect();
    ranked.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    ranked.into_iter().map(|(_, _, entry)| entry).collect()
}
