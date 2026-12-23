//! When each word of a server's speech is heard, and how loud it is (upstream's
//! `createTimedWords`): what marks the words and moves the meter.

use serde::Deserialize;

/// A spoken word: UTF-16 places in the text that was sent, and seconds into its audio.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Word {
    pub start: usize,
    pub end: usize,
    pub start_seconds: f32,
    pub end_seconds: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Level {
    pub seconds: f32,
    pub level: f32,
}

/// One answer of the server's timings: the words and levels after those it was asked for.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Timings {
    pub words: Vec<Word>,
    pub levels: Vec<Level>,
    pub done: bool,
    pub duration_seconds: Option<f32>,
}

/// The server sends finite numbers, which are equal to themselves.
impl Eq for Timings {}

/// A seek to a word's start can land up to an MP3 frame before it; that still counts as the word.
const TOLERANCE: f32 = 0.06;
const RISE_MILLIS: f32 = 75.0;
const FALL_MILLIS: f32 = 200.0;

/// The word that is being said `seconds` into the audio.
#[must_use]
pub fn word_at(words: &[Word], seconds: f32) -> Option<&Word> {
    let past = words.partition_point(|word| word.start_seconds <= seconds + TOLERANCE);
    words.get(past.checked_sub(1)?)
}

/// The words of a text spread over its audio by length, with longer pauses after punctuation, for
/// a server that does not time them.
#[must_use]
#[expect(clippy::cast_precision_loss, reason = "the length of a sentence")]
pub fn estimate(text: &str, seconds: f32) -> Vec<Word> {
    let mut found: Vec<(usize, usize, usize)> = Vec::new();
    let mut at = 0;
    let mut open: Option<(usize, char)> = None;
    for letter in text.chars().chain([' ']) {
        if letter.is_whitespace() {
            if let Some((start, last)) = open.take() {
                let pause = match last {
                    '.' | '!' | '?' | '。' | '！' | '？' => 4,
                    ',' | ';' | ':' | '，' | '、' | '；' | '：' => 2,
                    _ => 0,
                };
                found.push((start, at, at - start + 1 + pause));
            }
        } else {
            let start = open.map_or(at, |(start, _)| start);
            open = Some((start, letter));
        }
        at += letter.len_utf16();
    }
    let total: usize = found.iter().map(|word| word.2).sum();
    let mut before = 0;
    let time = |weight: usize| weight as f32 / total as f32 * seconds;
    found
        .into_iter()
        .map(|(start, end, weight)| {
            let start_seconds = time(before);
            before += weight;
            Word {
                start,
                end,
                start_seconds,
                end_seconds: time(before),
            }
        })
        .collect()
}

/// The byte of `text` at its UTF-16 place `units`, which is how the server counts.
#[must_use]
pub fn byte_at(text: &str, units: usize) -> usize {
    let mut before = 0;
    for (byte, letter) in text.char_indices() {
        if before >= units {
            return byte;
        }
        before += letter.len_utf16();
    }
    text.len()
}

/// The loudness `seconds` into the audio: the nearest level, or 0 past those that have arrived.
#[must_use]
pub fn level_at(levels: &[Level], seconds: f32) -> f32 {
    let next = levels.partition_point(|level| level.seconds <= seconds);
    let before = next.checked_sub(1).and_then(|at| levels.get(at));
    let Some(after) = levels.get(next) else {
        // Past the last level by more than the spacing, the audio is not measured yet.
        let earlier = next.checked_sub(2).and_then(|at| levels.get(at));
        let spacing = before
            .zip(earlier)
            .map_or(0.0, |(last, earlier)| last.seconds - earlier.seconds);
        return before
            .filter(|last| seconds - last.seconds <= spacing)
            .map_or(0.0, |last| last.level);
    };
    match before {
        Some(before) if after.seconds - seconds >= seconds - before.seconds => before.level,
        _ => after.level,
    }
}

/// Eases the meter from `previous` toward `target`, `millis` later: quick to rise, slower to
/// fall.
#[must_use]
pub fn smooth(previous: f32, target: f32, millis: f32) -> f32 {
    let over = if target > previous {
        RISE_MILLIS
    } else {
        FALL_MILLIS
    };
    target + (previous - target) * (-millis / over).exp()
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn words_and_levels_are_found_as_upstream_finds_them() {
        let text = include_str!("../../tests/upstream/expected/read_aloud_words.json");
        let recorded: Value = serde_json::from_str(text).unwrap();
        let timing = &recorded["timing"];
        let text = timing["text"].as_str().unwrap();
        let words = estimate(text, 8.0);
        let theirs = timing["estimated"].as_array().unwrap();
        assert_eq!(words.len(), theirs.len());
        for (word, one) in words.iter().zip(theirs) {
            assert_eq!(one[0], word.start);
            assert_eq!(one[1], word.end);
            // JSON writes a whole number without a point, so numbers are compared as numbers.
            assert_eq!(one[2].as_f64(), Some(round(word.start_seconds)));
        }
        for case in timing["levelAt"].as_array().unwrap() {
            let levels: Vec<Level> = serde_json::from_value(timing["levels"].clone()).unwrap();
            #[expect(clippy::cast_possible_truncation, reason = "a small number")]
            let seconds = case[0].as_f64().unwrap() as f32;
            let ours = level_at(&levels, seconds);
            assert_eq!(case[1].as_f64(), Some(round(ours)), "{seconds}");
        }
    }

    fn round(value: f32) -> f64 {
        (f64::from(value) * 1000.0).round() / 1000.0
    }
}
