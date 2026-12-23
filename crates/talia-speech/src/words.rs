//! The words of a text being read: the pieces it goes in
//! (`splitReadAloudSpans`) and the times of its words from the times of its
//! characters (`alignedWords`). Offsets are in UTF-16 units, as the web app
//! counts.

use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use talia_prims::js;

use crate::cloud::synthesize::thousandths;

/// A piece of the text and where it starts in it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Span {
    pub start: usize,
    pub text: String,
}

/// Ends of sentences; the first two only before a space.
static SENTENCE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"([.!?]["'”’)\]]*|[؟۔।॥])|[。！？]["'”’）」』]?[”’）」』]*"#).ok()
});

/// Where the last sentence within `limit` units of `rest` ends.
fn sentence_end(rest: &[u16], limit: usize) -> Option<usize> {
    let slice = String::from_utf16_lossy(&rest[..rest.len().min(limit + 1)]);
    SENTENCE
        .as_ref()?
        .captures_iter(&slice)
        .filter_map(|found| {
            let end = found.get(0)?.end();
            let spaced = found.get(1).is_none()
                || slice[end..]
                    .chars()
                    .next()
                    .is_some_and(js::is_js_whitespace);
            let at = js::utf16_len(&slice[..end]);
            (spaced && at <= limit).then_some(at)
        })
        .last()
}

/// The text in pieces of at most `limit` units, cut at sentence ends where
/// there is one.
pub(crate) fn split_spans(text: &str, limit: usize) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut rest = js::trim(text).encode_utf16().collect::<Vec<_>>();
    let mut offset = js::utf16_len(text) - js::utf16_len(js::trim_start(text));
    while rest.len() > limit {
        let space = || rest[..limit].iter().rposition(|unit| *unit == 0x20);
        let at = sentence_end(&rest, limit).or_else(space);
        let mut at = at.filter(|at| *at > 0).unwrap_or(limit);
        // Never between the two halves of one character.
        if (0xd800..=0xdbff).contains(&rest[at - 1]) && at > 1 {
            at -= 1;
        }
        let piece = String::from_utf16_lossy(&rest[..at]);
        spans.push(Span {
            start: offset,
            text: js::trim(&piece).to_owned(),
        });
        let next = String::from_utf16_lossy(&rest[at..]);
        offset += at + js::utf16_len(&next) - js::utf16_len(js::trim_start(&next));
        rest = js::trim(&next).encode_utf16().collect();
    }
    if !rest.is_empty() {
        spans.push(Span {
            start: offset,
            text: String::from_utf16_lossy(&rest),
        });
    }
    spans
}

/// A word of the request's text and when it is spoken (`SpeechSynthesisWord`).
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Word {
    pub start: usize,
    pub end: usize,
    pub start_seconds: f64,
    pub end_seconds: f64,
}

#[derive(Deserialize)]
pub(crate) struct Alignment {
    characters: Vec<String>,
    character_start_times_seconds: Vec<f64>,
    character_end_times_seconds: Vec<f64>,
}

/// Turns the alignment of a text's characters into its words. Once the
/// characters stop matching the text no more words come.
pub(crate) struct Aligner<'a> {
    text: &'a str,
    /// The byte and the unit where the next character stands.
    at: usize,
    unit: usize,
    matching: bool,
    open: Option<Word>,
    /// Whether the open word took any time: emoji take none.
    voiced: bool,
}

impl<'a> Aligner<'a> {
    pub(crate) fn new(text: &'a str) -> Self {
        Self {
            text,
            at: 0,
            unit: 0,
            matching: true,
            open: None,
            voiced: false,
        }
    }

    fn close(&mut self, words: &mut Vec<Word>) {
        if let Some(word) = self.open.take()
            && self.voiced
        {
            words.push(word);
        }
        self.voiced = false;
    }

    /// The words this part of the alignment completes.
    pub(crate) fn push(&mut self, alignment: &Alignment) -> Vec<Word> {
        let mut words = Vec::new();
        for (index, character) in alignment.characters.iter().enumerate() {
            if !self.matching {
                break;
            }
            let start = alignment.character_start_times_seconds.get(index);
            let end = alignment.character_end_times_seconds.get(index);
            let (Some(&start), Some(&end)) = (start, end) else {
                self.matching = false;
                self.open = None;
                break;
            };
            if !self.text[self.at..].starts_with(character.as_str()) {
                self.matching = false;
                self.open = None;
                break;
            }
            let units = js::utf16_len(character);
            if !character.is_empty() && character.chars().all(js::is_js_whitespace) {
                self.close(&mut words);
            } else {
                let open = self.open.as_ref();
                let word = Word {
                    start: open.map_or(self.unit, |open| open.start),
                    end: self.unit + units,
                    start_seconds: open
                        .filter(|_| self.voiced)
                        .map_or_else(|| thousandths(start), |open| open.start_seconds),
                    end_seconds: open
                        .filter(|_| end == start)
                        .map_or_else(|| thousandths(end), |open| open.end_seconds),
                };
                self.open = Some(word);
                if end > start {
                    self.voiced = true;
                }
            }
            self.at += character.len();
            self.unit += units;
        }
        words
    }

    /// The last word, when the alignment reached the text's end.
    pub(crate) fn end(&mut self) -> Vec<Word> {
        let mut words = Vec::new();
        if self.matching && self.at == self.text.len() {
            self.close(&mut words);
        }
        words
    }
}
