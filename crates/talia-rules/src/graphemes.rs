//! Cutting text without splitting a grapheme, as upstream does it itself
//! (`graphemeCutIndex` and `trimCutPrefix`, `packages/shared/src/String.ts`).
//! Its rules are not quite UAX #29, so a segmenter would not do.

use std::sync::LazyLock;

use regex::Regex;
use talia_prims::js;

const ZWJ: char = '\u{200d}';

macro_rules! class {
    ($name:ident, $pattern:expr) => {
        fn $name(c: char) -> bool {
            static CLASS: LazyLock<Regex> =
                LazyLock::new(|| Regex::new($pattern).expect("the class is written here"));
            CLASS.is_match(c.encode_utf8(&mut [0; 4]))
        }
    };
}

class!(
    extends,
    r"[\p{M}\p{Grapheme_Extend}\p{Emoji_Modifier}\x{e33}\x{eb3}]"
);
class!(extends_emoji, r"[\p{Grapheme_Extend}\p{Emoji_Modifier}]");
class!(pictograph, r"\p{Extended_Pictographic}");
class!(
    prepends,
    r"[\x{600}-\x{605}\x{6dd}\x{70f}\x{890}\x{891}\x{8e2}\x{d4e}\x{110bd}\x{110cd}\x{111c2}\x{111c3}\x{113d1}\x{1193f}\x{11941}\x{11a84}-\x{11a89}\x{11d46}\x{11f02}]"
);
class!(
    control,
    r"[\p{Cc}\p{Zl}\p{Zp}\p{Cf}[\p{Cn}&&\p{Default_Ignorable_Code_Point}]]"
);
class!(
    conjunct_linker,
    r"[\x{94d}\x{9cd}\x{acd}\x{b4d}\x{c4d}\x{d4d}\x{1039}\x{17d2}\x{1a60}\x{1b44}\x{1bab}\x{a9c0}\x{aaf6}\x{10a3f}\x{11133}\x{113d0}\x{1193e}\x{11a47}\x{11a99}\x{11f42}]"
);
class!(
    conjunct_consonant,
    r"[\x{915}-\x{939}\x{958}-\x{95f}\x{978}-\x{97f}\x{995}-\x{9a8}\x{9aa}-\x{9b0}\x{9b2}\x{9b6}-\x{9b9}\x{9dc}-\x{9dd}\x{9df}\x{9f0}-\x{9f1}\x{a95}-\x{aa8}\x{aaa}-\x{ab0}\x{ab2}-\x{ab3}\x{ab5}-\x{ab9}\x{af9}\x{b15}-\x{b28}\x{b2a}-\x{b30}\x{b32}-\x{b33}\x{b35}-\x{b39}\x{b5c}-\x{b5d}\x{b5f}\x{b71}\x{c15}-\x{c28}\x{c2a}-\x{c39}\x{c58}-\x{c5a}\x{d15}-\x{d3a}\x{1000}-\x{102a}\x{103f}\x{1050}-\x{1055}\x{105a}-\x{105d}\x{1061}\x{1065}-\x{1066}\x{106e}-\x{1070}\x{1075}-\x{1081}\x{108e}\x{1780}-\x{17b3}\x{1a20}-\x{1a54}\x{1b0b}-\x{1b0c}\x{1b13}-\x{1b33}\x{1b45}-\x{1b4c}\x{1b83}-\x{1ba0}\x{1bae}-\x{1baf}\x{1bbb}-\x{1bbd}\x{a989}-\x{a98b}\x{a98f}-\x{a9b2}\x{a9e0}-\x{a9e4}\x{a9e7}-\x{a9ef}\x{a9fa}-\x{a9fe}\x{aa60}-\x{aa6f}\x{aa71}-\x{aa73}\x{aa7a}\x{aa7e}-\x{aa7f}\x{aae0}-\x{aaea}\x{abc0}-\x{abda}\x{10a00}\x{10a10}-\x{10a13}\x{10a15}-\x{10a17}\x{10a19}-\x{10a35}\x{11103}-\x{11126}\x{11144}\x{11147}\x{11380}-\x{11389}\x{1138b}\x{1138e}\x{11390}-\x{113b5}\x{11900}-\x{11906}\x{11909}\x{1190c}-\x{11913}\x{11915}-\x{11916}\x{11918}-\x{1192f}\x{11a00}\x{11a0b}-\x{11a32}\x{11a50}\x{11a5c}-\x{11a83}\x{11f04}-\x{11f10}\x{11f12}-\x{11f33}]"
);
class!(
    conjunct_extends,
    r"[[\p{Grapheme_Extend}\p{Emoji_Modifier}\x{200d}]--\x{200c}]"
);
class!(regional_indicator, r"\p{Regional_Indicator}");

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hangul {
    L,
    V,
    T,
    Lv,
    Lvt,
}

fn hangul(c: char) -> Option<Hangul> {
    match c {
        // Every 28th precomposed syllable has no final consonant.
        '\u{ac00}'..='\u{d7a3}' if (u32::from(c) - 0xac00) % 28 == 0 => Some(Hangul::Lv),
        '\u{ac00}'..='\u{d7a3}' => Some(Hangul::Lvt),
        '\u{1100}'..='\u{115f}' | '\u{a960}'..='\u{a97c}' => Some(Hangul::L),
        '\u{1160}'..='\u{11a7}' | '\u{d7b0}'..='\u{d7c6}' => Some(Hangul::V),
        '\u{11a8}'..='\u{11ff}' | '\u{d7cb}'..='\u{d7fb}' => Some(Hangul::T),
        _ => None,
    }
}

fn joins(before: char, after: char) -> bool {
    use Hangul::{L, Lv, Lvt, T, V};
    matches!(
        (hangul(before), hangul(after)),
        (Some(L), Some(L | V | Lv | Lvt)) | (Some(Lv | V), Some(V | T)) | (Some(Lvt | T), Some(T))
    )
}

fn breaks(c: char) -> bool {
    control(c) && !prepends(c) && !extends(c) && c != ZWJ
}

/// Moves a cut before `characters[end]` back so that it does not split a
/// grapheme cluster.
pub(crate) fn grapheme_cut_index(characters: &[char], mut end: usize) -> usize {
    let at = |index: usize| characters.get(index).copied();
    let before = |index: usize| index.checked_sub(1).and_then(at);
    if before(end) == Some('\r') && at(end) == Some('\n') {
        return end - 1;
    }
    if at(end).is_some_and(breaks) {
        return end;
    }
    // A joiner always belongs to the character before it.
    while end > 0 && at(end).is_some_and(|c| extends(c) || c == ZWJ) {
        if before(end).is_some_and(breaks) {
            break;
        }
        end -= 1;
    }
    while end > 0
        && let (Some(left), Some(right)) = (before(end), at(end))
        && joins(left, right)
    {
        end -= 1;
    }
    while end > 0 && at(end).is_some_and(conjunct_consonant) {
        let mut start = end - 1;
        let mut linked = false;
        while start > 0 {
            let Some(c) = at(start) else { break };
            let linker = conjunct_linker(c);
            if !linker && !conjunct_extends(c) {
                break;
            }
            linked |= linker;
            start -= 1;
        }
        if !linked || !at(start).is_some_and(conjunct_consonant) {
            break;
        }
        end = start;
    }
    while end > 0 {
        let joiner = end - 1;
        if at(joiner) != Some(ZWJ) || !at(end).is_some_and(pictograph) {
            break;
        }
        let mut start = joiner.checked_sub(1);
        while let Some(index) = start
            && at(index).is_some_and(extends_emoji)
        {
            start = index.checked_sub(1);
        }
        let Some(start) = start.filter(|index| at(*index).is_some_and(pictograph)) else {
            break;
        };
        end = start;
    }
    // Regional indicators pair up from the start of their run, so an odd count
    // before the cut means it would split a flag.
    if at(end).is_some_and(regional_indicator) {
        let paired = characters[..end]
            .iter()
            .rev()
            .take_while(|c| regional_indicator(**c))
            .count();
        end -= paired % 2;
    }
    while end > 0 && end < characters.len() && before(end).is_some_and(prepends) {
        end -= 1;
    }
    end
}

/// Trims a cut prefix, also dropping trailing Prepend characters that would
/// join `next`.
pub(crate) fn trim_cut_prefix<'a>(prefix: &'a str, next: &str) -> &'a str {
    let trimmed = js::trim_end(prefix);
    let after = if trimmed.len() < prefix.len() {
        &prefix[trimmed.len()..]
    } else {
        next
    };
    if after.chars().next().is_none_or(breaks) {
        return trimmed;
    }
    let kept = trimmed.trim_end_matches(prepends);
    if kept.len() == trimmed.len() {
        trimmed
    } else {
        trim_cut_prefix(kept, &trimmed[kept.len()..])
    }
}
