//! Where a name or a path is cut when it is too long: its end stays (`ui/middle-truncate.tsx`).

/// How much of the end stays, where nothing better is found.
const TAIL: usize = 10;
/// The longest last part of a path that stays whole.
const PART: usize = 16;
/// The shortest word that stays by itself.
const WORD: usize = 4;

/// How many characters of the end stay in sight (`splitForMiddleTruncate`): the last part of a
/// path, or its last words. None where the value is too short to be cut in the middle.
///
/// The web app moves the cut to the start of a letter with its marks. Rune counts whole letters,
/// so there a little more of the end stays.
#[must_use]
pub fn tail(value: &str) -> Option<usize> {
    let chars: Vec<char> = value.chars().collect();
    let count = chars.len();
    let slash = chars.iter().rposition(|one| *one == '/');
    let part = slash.filter(|at| *at > 0).map(|at| count - at - 1);
    let keep = part
        .filter(|part| (1..=PART).contains(part))
        .unwrap_or(TAIL);
    if count <= keep + 4 {
        return None;
    }
    let starts_word = |at: &usize| matches!(chars[at - 1], '-' | '_' | '.' | '/');
    let cut = count - keep;
    if starts_word(&cut) {
        return Some(keep);
    }
    // A shorter end is better than a longer one: more of the start can be read.
    let shorter = (cut + 1..=count - WORD).find(starts_word);
    let longer = || {
        let first = count.saturating_sub(PART).max(5);
        (first..cut).rev().find(starts_word)
    };
    Some(count - shorter.or_else(longer).unwrap_or(cut))
}

#[cfg(test)]
mod tests {
    use super::tail;
    use serde_json::Value;

    #[test]
    fn the_end_that_stays_is_the_web_apps() {
        let all: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/middle.json"))
                .expect("the recorded answers");
        let all = all.as_array().expect("a list");
        assert!(all.len() > 20);
        for one in all {
            let value = one["value"].as_str().expect("a value");
            let expected = one["tail"].as_str().map(|tail| tail.chars().count());
            assert_eq!(tail(value), expected, "{value}");
        }
    }
}
