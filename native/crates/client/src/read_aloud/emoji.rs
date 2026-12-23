//! Emoji by the names screen readers give them, as upstream's `readAloudEmoji.ts` names them for
//! the voice: the Unicode CLDR short names, from emojibase (MIT), written to `emoji_names.txt` by
//! `tests/upstream/read_aloud_words.mjs`.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

struct Names {
    /// Code points in hex, joined by `-`, without presentation selectors and skin tones.
    by_points: HashMap<&'static str, &'static str>,
    /// The characters an emoji starts with.
    firsts: HashSet<char>,
}

static NAMES: LazyLock<Names> = LazyLock::new(|| {
    let by_points: HashMap<_, _> = include_str!("emoji_names.txt")
        .lines()
        .filter_map(|line| line.split_once(' '))
        .collect();
    let firsts = by_points
        .keys()
        .filter_map(|points| {
            let first = points.split('-').next()?;
            char::from_u32(u32::from_str_radix(first, 16).ok()?)
        })
        .filter(|first| !first.is_ascii() && !regional(*first))
        .collect();
    Names { by_points, firsts }
});

fn regional(letter: char) -> bool {
    ('\u{1F1E6}'..='\u{1F1FF}').contains(&letter)
}

/// A presentation selector or a skin tone: neither changes an emoji's name.
fn variant(letter: char) -> bool {
    letter == '\u{FE0F}' || ('\u{1F3FB}'..='\u{1F3FF}').contains(&letter)
}

/// How many of `letters` from `at` on are one emoji; none when no emoji starts there.
pub(super) fn length(letters: &[char], at: usize) -> Option<usize> {
    let letter = |index: usize| letters.get(index).copied();
    let first = letter(at)?;
    if regional(first) {
        return letter(at + 1).is_some_and(regional).then_some(2);
    }
    if matches!(first, '#' | '*' | '0'..='9') {
        let mark = at + 1 + usize::from(letter(at + 1) == Some('\u{FE0F}'));
        return (letter(mark) == Some('\u{20E3}')).then(|| mark + 1 - at);
    }
    if !NAMES.firsts.contains(&first) {
        return None;
    }
    let mut end = at + 1;
    loop {
        while letter(end).is_some_and(variant) {
            end += 1;
        }
        let joined = letter(end) == Some('\u{200D}')
            && letter(end + 1).is_some_and(|next| NAMES.firsts.contains(&next));
        if !joined {
            return Some(end - at);
        }
        end += 2;
    }
}

/// What an emoji is called, if it has a name.
pub(super) fn name(emoji: &[char]) -> Option<&'static str> {
    let points: Vec<String> = emoji
        .iter()
        .filter(|letter| !variant(**letter))
        .map(|letter| format!("{:04X}", u32::from(*letter)))
        .collect();
    NAMES.by_points.get(points.join("-").as_str()).copied()
}
