//! Where the word that is being said stands in the answer, so that it can be marked there. A voice
//! is given other words than are shown (a file's line, an emoji's name, a formula), so the longest
//! stretch of the sentence around the word that the answer does show is marked, and the word in it.

/// The stretch of the answer that is marked, and the word in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    /// Words the answer shows, and which of their places in it, counted from 0.
    pub stretch: String,
    pub nth: usize,
    /// The word being said, and which of its places in the stretch.
    pub word: String,
    pub word_nth: usize,
}

/// The words either side that are tried: a sentence is rarely longer, and each try searches the
/// answer.
const REACH: usize = 24;

fn bare(word: &str) -> &str {
    word.trim_matches(|letter: char| !letter.is_alphanumeric())
}

/// How often `needle` stands in `text`, without regard to case.
fn times(text: &str, needle: &str) -> usize {
    text.to_lowercase().matches(&needle.to_lowercase()).count()
}

/// The mark for the word of `pieces[at]` that holds the byte `byte`. `shown` says how often words
/// stand in the answer as it is shown.
pub fn mark(
    pieces: &[String],
    at: usize,
    byte: usize,
    shown: impl Fn(&str) -> usize,
) -> Option<Mark> {
    let piece = pieces.get(at)?;
    let byte = (0..=byte.min(piece.len()))
        .rev()
        .find(|at| piece.is_char_boundary(*at))?;
    let line_start = piece[..byte].rfind('\n').map_or(0, |found| found + 1);
    let line_end = piece[byte..]
        .find('\n')
        .map_or(piece.len(), |found| byte + found);
    let line = &piece[line_start..line_end];
    // Each word's place in the line.
    let words: Vec<(usize, &str)> = line
        .split_whitespace()
        .map(|word| (word.as_ptr() as usize - line.as_ptr() as usize, word))
        .collect();
    let current = words
        .iter()
        .rposition(|(start, _)| line_start + start <= byte)?;
    let word = bare(words[current].1);
    if word.is_empty() || shown(word) == 0 {
        return None;
    }
    let stretch = |from: usize, to: usize| {
        let start = words[from].0;
        let end = words[to].0 + words[to].1.len();
        // Without the mark that was added at the end of a line, and with the answer's own.
        let found = &line[start..end];
        found
            .trim_start_matches(|letter: char| !letter.is_alphanumeric())
            .trim_end_matches(|letter: char| !letter.is_alphanumeric())
    };
    let (mut from, mut to) = (current, current);
    while to + 1 < words.len() && to - current < REACH && shown(stretch(from, to + 1)) > 0 {
        to += 1;
    }
    while from > 0 && current - from < REACH && shown(stretch(from - 1, to)) > 0 {
        from -= 1;
    }
    let chosen = stretch(from, to);
    let start = chosen.as_ptr() as usize - piece.as_ptr() as usize;
    let before: usize = pieces[..at].iter().map(|one| times(one, chosen)).sum();
    let nth = before + times(&piece[..start], chosen);
    // The answer may show it less often than it is said, as a file's name is.
    let nth = nth.min(shown(chosen).saturating_sub(1));
    let inside = line_start + words[current].0;
    let word_nth = piece
        .get(start..inside.max(start))
        .map_or(0, |ahead| times(ahead, word));
    Some(Mark {
        stretch: chosen.to_owned(),
        nth,
        word: word.to_owned(),
        word_nth,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pieces(text: &str) -> Vec<String> {
        vec![text.to_owned()]
    }

    #[test]
    fn the_sentence_and_the_word_are_marked_and_what_is_not_shown_is_left_out() {
        let answer = "The lamp turns. The lamp is on. See `lamp.rs:3` now 🚀";
        let spoken = pieces("The lamp turns.\nThe lamp is on.\nSee lamp.rs line 3 now rocket.");
        let shown = |words: &str| times(answer, words);
        let at = |word: &str| spoken[0].rfind(word).unwrap();
        let second = mark(&spoken, 0, at("lamp is"), shown).unwrap();
        assert_eq!(
            (second.stretch.as_str(), second.nth, second.word.as_str()),
            ("The lamp is on", 0, "lamp")
        );
        let see = mark(&spoken, 0, at("See"), shown).unwrap();
        assert_eq!((see.stretch.as_str(), see.word.as_str()), ("See", "See"));
        assert_eq!(mark(&spoken, 0, at("rocket"), shown), None);
        let repeated = pieces("Go on.\nGo on.");
        let shown = |words: &str| times("Go on. Go on.", words);
        assert_eq!(mark(&repeated, 0, 7, shown).unwrap().nth, 1);
    }
}
