//! `countProjectMonogramGraphemes` (`packages/shared/src/projectMonogram.ts`):
//! how many characters a person sees in a monogram. A conjunct that a virama
//! joins is one, although Unicode splits some of them.

use std::sync::LazyLock;

use regex::Regex;
use unicode_segmentation::UnicodeSegmentation as _;

const TAI_THAM_CONSONANT: &str = r"[\x{1A20}-\x{1A54}]";
const TAI_THAM_EXTEND: &str =
    r"[\x{1A56}\x{1A58}-\x{1A5E}\x{1A62}\x{1A65}-\x{1A6C}\x{1A73}-\x{1A7C}\x{1A7F}\x{200D}]";

/// Anchored at the position asked about. One per script, then Khmer, then the
/// scripts whose next consonant stacks.
const CONJUNCT: &str = concat!(
    r"^(?:",
    r"\x{094D}\x{200D}?[\x{0915}-\x{0939}\x{0958}-\x{095F}\x{0978}-\x{097F}]",
    r"|(?:\x{09CD}\x{200D}?|\x{200D}\x{09CD})[\x{0995}-\x{09B9}\x{09DC}-\x{09DF}\x{09F0}\x{09F1}]",
    r"|\x{0A4D}\x{200D}?[\x{0A15}-\x{0A39}\x{0A59}-\x{0A5E}]",
    r"|\x{0ACD}\x{200D}?[\x{0A95}-\x{0AB9}\x{0AF9}]",
    r"|\x{0B4D}\x{200D}?[\x{0B15}-\x{0B39}\x{0B5C}-\x{0B5F}\x{0B71}]",
    r"|\x{0C4D}\x{200D}?[\x{0C15}-\x{0C39}\x{0C58}-\x{0C5A}\x{0C5D}]",
    r"|\x{0CCD}\x{200D}?[\x{0C95}-\x{0CB9}\x{0CDD}\x{0CDE}]",
    r"|\x{0D4D}[\x{0D15}-\x{0D3A}]",
    r"|\x{11046}\x{200D}?[\x{11013}-\x{11037}]",
    r"|\x{1134D}\x{200D}?[\x{11315}-\x{11339}]",
    r"|\x{115BF}\x{200D}?[\x{1158E}-\x{115AE}]",
    r"|\x{17D2}[\x{1780}-\x{17A2}]",
    r"|(?:\x{0DCA}\x{200D}|\x{200D}\x{0DCA})[\x{0D9A}-\x{0DC6}]",
    r"|\x{1039}[\x{1000}-\x{1021}]",
    r"|\x{1B44}[\x{1B0B}\x{1B0C}\x{1B13}-\x{1B33}\x{1B45}-\x{1B4C}]",
    r"|\x{1BAB}\x{200D}?[\x{1B8A}-\x{1BA0}\x{1BAE}\x{1BAF}\x{1BBB}-\x{1BBD}]",
    r"|\x{A9C0}[\x{A989}-\x{A98B}\x{A98F}-\x{A9B2}]",
    r"|\x{AAF6}\x{200D}?[\x{AAE0}-\x{AAEA}\x{ABC0}-\x{ABDA}]",
    r")",
);

/// Conjuncts that only count after a letter of their own script: the letter
/// before, and the conjunct.
const AFTER: [(&str, &str); 3] = [
    (
        r"\p{sc=Chakma}$",
        r"^\x{11133}\x{200D}?[\x{11107}-\x{11126}\x{11144}\x{11147}]",
    ),
    (r"\p{sc=Newa}$", r"^\x{11442}\x{200D}?[\x{1140E}-\x{11434}]"),
    (
        r"[\x{11F00}-\x{11F5F}]$",
        r"^\x{11F42}\x{200D}?[\x{11F12}-\x{11F33}]",
    ),
];

struct Patterns {
    tai_tham_stack: Regex,
    conjunct: Regex,
    after: Vec<(Regex, Regex)>,
    base: Regex,
    mark: Regex,
    excluded_spacing_marks: Regex,
}

fn pattern(text: &str) -> Regex {
    Regex::new(text).expect("the pattern is fixed")
}

static PATTERNS: LazyLock<Patterns> = LazyLock::new(|| Patterns {
    tai_tham_stack: pattern(&format!(
        r"({TAI_THAM_CONSONANT})(?:{TAI_THAM_EXTEND}*\x{{1A60}}{TAI_THAM_EXTEND}*{TAI_THAM_CONSONANT})+"
    )),
    conjunct: pattern(CONJUNCT),
    after: AFTER
        .iter()
        .map(|(before, conjunct)| (pattern(before), pattern(conjunct)))
        .collect(),
    base: pattern(r"^[\p{L}\p{N}]"),
    mark: pattern(r"^\p{M}"),
    excluded_spacing_marks: pattern(
        r"[\x{102B}\x{102C}\x{1038}\x{1062}-\x{1064}\x{1067}-\x{106D}\x{1083}\x{1087}-\x{108C}\x{108F}\x{109A}-\x{109C}\x{1A61}\x{1A63}\x{1A64}\x{AA7B}\x{AA7D}\x{11720}\x{11721}]",
    ),
});

/// Where a conjunct that starts at `at` ends.
fn conjunct_at(text: &str, at: usize) -> Option<usize> {
    let (before, rest) = text.split_at(at);
    let found = PATTERNS.conjunct.find(rest).or_else(|| {
        PATTERNS
            .after
            .iter()
            .filter(|(letter, _)| letter.is_match(before))
            .find_map(|(_, conjunct)| conjunct.find(rest))
    })?;
    Some(at + found.end())
}

fn mark_end(text: &str, at: usize) -> Option<usize> {
    PATTERNS
        .mark
        .find(&text[at..])
        .map(|found| at + found.end())
}

/// Reduces `letter + marks + (conjunct + marks)+` to `letter + marks`. Upstream
/// does it with one expression, whose lookahead `regex` does not have.
fn fold_clusters(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(next) = text[at..].chars().next() {
        let after_base = at + next.len_utf8();
        if PATTERNS.base.is_match(&text[at..]) {
            let mut ends = vec![after_base];
            while let Some(end) = mark_end(text, ends[ends.len() - 1]) {
                ends.push(end);
            }
            // Greedy, then backtracking: the longest head a conjunct follows.
            let head = ends
                .iter()
                .rev()
                .find_map(|&end| conjunct_at(text, end).map(|first| (end, first)));
            if let Some((head, mut end)) = head {
                out.push_str(&text[at..head]);
                loop {
                    if let Some(next) = conjunct_at(text, end) {
                        end = next;
                    } else if let Some(next) = mark_end(text, end) {
                        end = next;
                    } else {
                        break;
                    }
                }
                at = end;
                continue;
            }
        }
        out.push(next);
        at = after_base;
    }
    out
}

pub(crate) fn count_graphemes(text: &str) -> usize {
    let stacked = PATTERNS.tai_tham_stack.replace_all(text, "${1}");
    let folded = fold_clusters(&stacked);
    let spaced = PATTERNS.excluded_spacing_marks.replace_all(&folded, "");
    // NFKC spells Thai and Lao sara am as nikhahit plus aa, still one vowel.
    let mut previous = None;
    let normalized: String = spaced
        .chars()
        .filter(|&c| {
            let joined = matches!(previous, Some('\u{0E4D}' | '\u{0ECD}'))
                && matches!(c, '\u{0E32}' | '\u{0EB2}');
            previous = Some(c);
            !joined
        })
        .collect();
    normalized.graphemes(true).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_as_upstream_does() {
        let cases: Vec<(String, usize)> =
            serde_json::from_str(include_str!("../tests/fixtures/monogram.json"))
                .expect("the fixtures are pairs");
        let wrong: Vec<_> = cases
            .iter()
            .filter(|(text, count)| count_graphemes(text) != *count)
            .map(|(text, count)| (text.escape_unicode().to_string(), *count))
            .collect();
        assert!(
            wrong.is_empty(),
            "{} of {}: {:?}",
            wrong.len(),
            cases.len(),
            &wrong[..wrong.len().min(12)]
        );
    }
}
