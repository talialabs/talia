//! GFM footnotes for a Markdown renderer that has none, shown as the web app shows them
//! (`remark-gfm`): each reference is its number, raised, and the definitions that are referred to
//! are a numbered list after the words.

use std::ops::Range;

use rune_markdown::{Event, Options, Parser, Tag};

/// The words without their definitions, and the list of those that are referred to.
#[derive(Debug, PartialEq, Eq)]
pub struct Footnoted {
    pub words: String,
    /// A Markdown list; empty when nothing is referred to.
    pub notes: String,
}

struct Found {
    at: Range<usize>,
    label: String,
}

const RAISED: [char; 10] = ['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹'];
/// Keeps two numbers that stand side by side apart.
const BETWEEN: char = '\u{200a}';

/// `None` when the text defines no footnote: it is then shown as it is.
#[must_use]
pub fn footnoted(text: &str) -> Option<Footnoted> {
    if !text.contains("[^") {
        return None;
    }
    let mut references = Vec::new();
    let mut definitions = Vec::new();
    for (event, at) in Parser::new_ext(text, Options::all()).into_offset_iter() {
        let (list, label) = match event {
            Event::FootnoteReference(label) => (&mut references, label),
            Event::Start(Tag::FootnoteDefinition(label)) => (&mut definitions, label),
            _ => continue,
        };
        let label = label.to_lowercase();
        list.push(Found { at, label });
    }
    if definitions.is_empty() {
        return None;
    }
    let numbered = numbered(&references, &definitions);
    let number = |label: &str| {
        let found = numbered
            .iter()
            .position(|&one| definitions[one].label == label);
        found.map(|at| at + 1)
    };
    // A part of the text, its references written as their numbers.
    let written = |part: Range<usize>| {
        let mut out = String::new();
        let mut from = part.start;
        for one in &references {
            if one.at.start < from || one.at.end > part.end {
                continue;
            }
            let Some(number) = number(&one.label) else {
                continue;
            };
            out.push_str(&text[from..one.at.start]);
            if out.ends_with(RAISED) {
                out.push(BETWEEN);
            }
            out.extend(
                number
                    .to_string()
                    .bytes()
                    .map(|digit| RAISED[usize::from(digit - b'0')]),
            );
            from = one.at.end;
        }
        out.push_str(&text[from..part.end]);
        out
    };
    let mut words = String::new();
    let mut from = 0;
    for definition in &definitions {
        if definition.at.start >= from {
            words.push_str(&written(from..definition.at.start));
            from = definition.at.end;
        }
    }
    words.push_str(&written(from..text.len()));
    let notes = numbered
        .iter()
        .enumerate()
        .map(|(index, &one)| item(index + 1, &written(definitions[one].at.clone())));
    Some(Footnoted {
        words: words.trim_end().to_owned(),
        notes: notes.collect::<Vec<_>>().join("\n"),
    })
}

/// The definitions that are shown, in the order of their numbers: as the words first refer to
/// them, then those only another note refers to.
fn numbered(references: &[Found], definitions: &[Found]) -> Vec<usize> {
    let mut order = Vec::new();
    let add = |order: &mut Vec<usize>, label: &str| {
        // Of two definitions of one label the first holds.
        if let Some(one) = definitions.iter().position(|one| one.label == label)
            && !order.contains(&one)
        {
            order.push(one);
        }
    };
    let defining = |one: &Found| definitions.iter().any(|d| d.at.contains(&one.at.start));
    for reference in references.iter().filter(|one| !defining(one)) {
        add(&mut order, &reference.label);
    }
    let mut next = 0;
    while let Some(&at) = order.get(next) {
        let inside = &definitions[at].at;
        for reference in references
            .iter()
            .filter(|one| inside.contains(&one.at.start))
        {
            add(&mut order, &reference.label);
        }
        next += 1;
    }
    order
}

/// `[^label]: words` and its further lines as the item `number` of a list.
fn item(number: usize, definition: &str) -> String {
    let body = definition.split_once("]:").map_or("", |(_, body)| body);
    let marker = format!("{number}. ");
    let under = " ".repeat(marker.len());
    let mut lines = body.trim_end().lines();
    let mut out = marker;
    out.push_str(lines.next().unwrap_or_default().trim_start());
    for line in lines {
        let spaces = line.len() - line.trim_start_matches(' ').len();
        out.push('\n');
        if !line.trim().is_empty() {
            out.push_str(&under);
            out.push_str(&line[spaces.min(4)..]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    /// The numbers, raised or not, in the order they stand in.
    fn raised(text: &str) -> Vec<usize> {
        let mut found = Vec::new();
        let mut number = None;
        for letter in text.chars().chain([' ']) {
            match RAISED.iter().position(|&one| one == letter) {
                Some(digit) => number = Some(number.unwrap_or(0) * 10 + digit),
                None => found.extend(number.take()),
            }
        }
        found
    }

    #[test]
    fn numbers_and_notes_are_those_of_the_web_apps_renderer() {
        let text = include_str!("../tests/upstream/expected/footnotes.json");
        let all: Value = serde_json::from_str(text).expect("recorded answers");
        for one in all.as_array().expect("a list") {
            let text = one["text"].as_str().expect("a text");
            let numbers: Vec<usize> =
                serde_json::from_value(one["numbers"].clone()).expect("numbers");
            let notes: Vec<String> = serde_json::from_value(one["notes"].clone()).expect("notes");
            let Some(got) = footnoted(text) else {
                assert!(numbers.is_empty() && notes.is_empty(), "{text:?}");
                continue;
            };
            assert_eq!(raised(&got.words), numbers, "{text:?}");
            let starts = got
                .notes
                .lines()
                .filter(|line| !line.starts_with(' ') && !line.is_empty());
            assert_eq!(starts.count(), notes.len(), "{text:?}: {}", got.notes);
            for (at, words) in notes.iter().enumerate() {
                assert!(
                    got.notes.contains(&format!("{}. {words}", at + 1)),
                    "{text:?}: {}",
                    got.notes
                );
            }
        }
    }

    #[test]
    fn a_definition_leaves_the_words_and_its_further_lines_stay_in_its_item() {
        let got = footnoted("a[^x]\n\n[^x]: one\n\n    two\n\nafter").expect("footnotes");
        assert_eq!(
            got.words.split_whitespace().collect::<Vec<_>>(),
            ["a¹", "after"]
        );
        assert_eq!(got.notes, "1. one\n\n   two");
    }
}
