//! The words as they come, as an empty message field shows them: pale until they are sure, fading
//! in as `VoicePreviewDomController` of refurnish does it. They are drawn and nothing else: the
//! draft gets the final transcript only.

use rune::Easing;
use talia_native_client::time::Millis;

use super::{Main, Phase};

/// How much of the text's colour a word has that the engine may still change.
pub const PALE: f32 = 0.5;
const EASE: Easing = Easing::cubic(0.16, 1.0, 0.3, 1.0);
const SURE_IN: Millis = 300;
const PALE_IN: Millis = 160;
const TURNS: Millis = 240;
/// Of several words at once each begins this much after the one before it.
const APART: Millis = 36;
const APART_MOST: Millis = 144;
/// How often a fade is drawn.
const FRAME: Millis = 33;
pub(super) const WAKE: rune::WakeKey = rune::WakeKey::new(45);

/// The colour's strength on its way from one value to another.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shade {
    from: f32,
    to: f32,
    since: Millis,
    length: Millis,
}

impl Shade {
    fn new(from: f32, to: f32, since: Millis, length: Millis) -> Self {
        Self {
            from,
            to,
            since,
            length,
        }
    }

    #[expect(clippy::cast_precision_loss, reason = "less than a second")]
    fn at(self, now: Millis) -> f32 {
        if now >= self.ends() {
            return self.to;
        }
        let gone = (now - self.since).max(0) as f32 / self.length as f32;
        self.from + (self.to - self.from) * EASE.eval(gone)
    }

    fn ends(self) -> Millis {
        self.since + self.length
    }
}

#[derive(Clone, Debug)]
struct Word {
    /// Its bytes in the text.
    start: usize,
    end: usize,
    /// How many of them are sure: engines settle parts of a word too.
    sure: usize,
    sure_shade: Shade,
    pale_shade: Shade,
}

impl Word {
    fn turns(&mut self, sure: usize, now: Millis) {
        let whole = self.end - self.start;
        if sure == self.sure {
            return;
        }
        if self.sure == 0 {
            self.sure_shade = Shade::new(self.pale_shade.at(now), 1.0, now, TURNS);
        } else if self.sure == whole {
            self.pale_shade = Shade::new(self.sure_shade.at(now), PALE, now, TURNS);
        }
        self.sure = sure;
    }
}

/// The words so far, and how strongly each is drawn.
#[derive(Clone, Debug, Default)]
pub struct LiveWords {
    text: String,
    words: Vec<Word>,
    /// Until when something of them moves.
    until: Millis,
    /// When they were last drawn moving.
    drawn: Millis,
}

/// Bytes of the text and how much of the text's colour they have.
pub type Shaded = (std::ops::Range<usize>, f32);

impl LiveWords {
    /// What the engine makes of the sound by `now`. A word that is as it was stays; the first one
    /// that is not and all behind it come in anew.
    pub(super) fn hear(&mut self, committed: &str, tentative: &str, now: Millis) {
        let all = format!("{committed}{tentative}");
        let before = all.len() - all.trim_start().len();
        let text = all.trim().to_owned();
        let settled = committed.len().saturating_sub(before).min(text.len());
        let found = split(&text);
        let same = (self.words.iter().zip(&found))
            .take_while(|(old, new)| self.text[old.start..old.end] == text[(*new).clone()])
            .count();
        self.words.truncate(same);
        for (at, range) in found.into_iter().enumerate() {
            let sure = settled.clamp(range.start, range.end) - range.start;
            if let Some(word) = self.words.get_mut(at) {
                (word.start, word.end) = (range.start, range.end);
                word.turns(sure, now);
            } else {
                let behind = Millis::try_from(at - same).unwrap_or(APART_MOST);
                let since = now + (behind * APART).min(APART_MOST);
                self.words.push(Word {
                    start: range.start,
                    end: range.end,
                    sure,
                    sure_shade: Shade::new(0.0, 1.0, since, SURE_IN),
                    pale_shade: Shade::new(0.0, PALE, since, PALE_IN),
                });
            }
        }
        self.text = text;
        let ends = |word: &Word| {
            let sure = (word.sure > 0).then(|| word.sure_shade.ends());
            let pale = (word.sure < word.end - word.start).then(|| word.pale_shade.ends());
            sure.max(pale)
        };
        self.until = self.words.iter().filter_map(ends).max().unwrap_or(now);
        self.drawn = now;
    }

    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// What is drawn in less than the text's full colour at `now`, or once nothing moves.
    #[must_use]
    pub fn shades(&self, now: Option<Millis>) -> Vec<Shaded> {
        let mut shades: Vec<Shaded> = Vec::new();
        let now = now.unwrap_or(Millis::MAX);
        for word in &self.words {
            let turn = word.start + word.sure;
            for (range, shade) in [
                (word.start..turn, word.sure_shade),
                (turn..word.end, word.pale_shade),
            ] {
                let strength = shade.at(now);
                if range.is_empty() || strength >= 1.0 {
                    continue;
                }
                match shades.last_mut() {
                    // The space between them has no colour of its own.
                    #[expect(clippy::float_cmp, reason = "the same value, not a near one")]
                    Some((last, same)) if *same == strength && last.end + 1 >= range.start => {
                        last.end = range.end;
                    }
                    _ => shades.push((range, strength)),
                }
            }
        }
        shades
    }

    /// Whether they are to be drawn again, and when to look next.
    fn moves(&mut self, now: Millis) -> (bool, Option<Millis>) {
        let changed = self.drawn < self.until && self.drawn < now;
        self.drawn = now;
        (changed, (now < self.until).then_some(now + FRAME))
    }
}

/// A word for every run without a space, and for every character of a script that writes none.
fn split(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut words = Vec::new();
    let mut open: Option<usize> = None;
    for (at, letter) in text.char_indices() {
        let alone = is_a_word(letter);
        if (alone || letter.is_whitespace())
            && let Some(start) = open.take()
        {
            words.push(start..at);
        }
        if alone {
            words.push(at..at + letter.len_utf8());
        } else if !letter.is_whitespace() {
            open.get_or_insert(at);
        }
    }
    words.extend(open.map(|start| start..text.len()));
    words
}

/// Han, Hiragana and Katakana.
fn is_a_word(letter: char) -> bool {
    matches!(letter,
        '\u{2e80}'..='\u{2fd5}' | '\u{3005}' | '\u{3007}' | '\u{3021}'..='\u{3029}'
        | '\u{3038}'..='\u{303b}' | '\u{3041}'..='\u{3096}' | '\u{309d}'..='\u{309f}'
        | '\u{30a1}'..='\u{30fa}' | '\u{30fd}'..='\u{30ff}' | '\u{31f0}'..='\u{31ff}'
        | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}'
        | '\u{ff66}'..='\u{ff6f}' | '\u{ff71}'..='\u{ff9d}' | '\u{20000}'..='\u{323af}')
}

impl Main {
    /// The words so far, while the open thread's message field is empty and shows them in the
    /// place of its placeholder. With text in it, or while it holds something else than they are
    /// for, they stand in a box over it.
    #[must_use]
    pub fn live_words(&self) -> Option<&LiveWords> {
        let empty = self.draft.text.is_empty() && !self.draft.is_composing();
        let here = empty && self.voice_device().live_words && self.dictation_is_for_the_field();
        let shown = self.dictating().filter(|_| here)?;
        let comes = matches!(shown.phase, Phase::Recording | Phase::Transcribing);
        let run = self.dictation.run.as_ref().filter(|_| comes)?;
        Some(&run.words).filter(|words| !words.text.is_empty())
    }

    /// How strongly they are drawn now; without motion each is there at once.
    #[must_use]
    pub fn live_words_now(&self) -> Vec<Shaded> {
        let now = (!self.moves_nothing()).then(|| self.time_noted());
        self.live_words()
            .map(|words| words.shades(now))
            .unwrap_or_default()
    }

    /// Brings the fading words on. True when they are to be drawn again.
    pub(super) fn move_live_words(&mut self, now: Millis, tx: &mut rune::Tx) -> bool {
        if self.moves_nothing() || self.live_words().is_none() {
            return false;
        }
        let Some(run) = &mut self.dictation.run else {
            return false;
        };
        let (changed, next) = run.words.moves(now);
        if let Some(next) = next {
            tx.wake_at_unix_key(WAKE, next);
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(words: &LiveWords, now: Millis) -> Vec<(&str, f32)> {
        let shades = words.shades(Some(now)).into_iter();
        shades
            .map(|(range, shade)| (&words.text[range], shade))
            .collect()
    }

    #[test]
    fn a_word_comes_in_and_turns_sure_without_coming_in_again() {
        let mut words = LiveWords::default();
        words.hear("", "check", 1_000);
        assert_eq!(at(&words, 1_000), [("check", 0.0)]);
        let [(_, half)] = at(&words, 1_030)[..] else {
            panic!("one word");
        };
        assert!(half > 0.0 && half < PALE, "{half}");
        assert_eq!(at(&words, 1_160), [("check", PALE)]);

        words.hear("check", "", 2_000);
        assert_eq!(at(&words, 2_000), [("check", PALE)]);
        let [(_, later)] = at(&words, 2_060)[..] else {
            panic!("one word");
        };
        assert!(later > PALE && later < 1.0, "{later}");
        assert!(at(&words, 2_240).is_empty());
    }

    #[test]
    fn a_corrected_word_and_what_is_behind_it_come_in_anew() {
        let mut words = LiveWords::default();
        words.hear("Open ", "the port now", 0);
        words.hear("Open ", "the report now", 5_000);
        assert_eq!(words.text(), "Open the report now");
        let shown = at(&words, 5_000);
        assert_eq!(shown, [("the", PALE), ("report now", 0.0)]);
        // The second of them later than the first.
        let shown = at(&words, 5_030);
        assert!(shown[1].1 > 0.0, "{shown:?}");
        assert_eq!(shown[2], ("now", 0.0));
        assert_eq!(at(&words, 5_000 + 36 + 160), [("the report now", PALE)]);
    }

    #[test]
    fn a_word_that_is_settled_in_parts_stays_too() {
        let mut words = LiveWords::default();
        words.hear("", " upload", 0);
        words.hear(" up", "load", 1_000);
        assert_eq!(words.text(), "upload");
        assert_eq!(at(&words, 1_240), [("load", PALE)]);
        words.hear(" upload", " it", 2_000);
        assert!(at(&words, 2_000).iter().all(|(word, _)| *word == "it"));
    }

    #[test]
    fn a_burst_ends_and_nothing_wakes_the_app_after_it() {
        let mut words = LiveWords::default();
        words.hear("one two three four five six seven", "", 0);
        assert_eq!(words.until, 144 + 300);
        assert_eq!(words.moves(100), (true, Some(133)));
        assert_eq!(words.moves(500), (true, None));
        assert_eq!(words.moves(533), (false, None));
        assert!(words.shades(None).is_empty());
    }

    #[test]
    fn scripts_without_spaces_come_in_by_the_character() {
        let ranges = split("今日は mixed テスト。");
        let words: Vec<_> = ranges.into_iter().map(|one| one.len()).collect();
        assert_eq!(words, [3, 3, 3, 5, 3, 3, 3, 3]);
    }
}
