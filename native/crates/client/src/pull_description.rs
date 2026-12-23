//! A task box of a pull request's description, pressed: which box of the body it is. The words
//! that are drawn are not the body (pictures and `:emoji:` names are rewritten, a long one is
//! cut), so the box is found by its number among the boxes, not by its place.

use crate::file_tools::markdown::with_task;

/// How long the list marker is that `item` starts with (`-`, `*`, `+`, `12.`, `3)`), with the
/// space behind it.
fn marker(item: &str) -> Option<usize> {
    let digits = item.len()
        - item
            .trim_start_matches(|one: char| one.is_ascii_digit())
            .len();
    let sign = if digits > 0 {
        { item[digits..].strip_prefix(['.', ')']) }.map(|_| digits + 1)?
    } else {
        item.starts_with(['-', '*', '+']).then_some(1)?
    };
    let after = &item[sign..];
    let space = after.len() - after.trim_start_matches([' ', '\t']).len();
    (space > 0).then_some(sign + space)
}

/// Where the `[` of each task box of `text` is (`- [ ]`, `1. [x]`, `- 1. [ ]`, also inside a
/// quote).
fn boxes(text: &str) -> Vec<usize> {
    let mut found = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let mut start = line.len() - line.trim_start_matches([' ', '\t', '>']).len();
        let mut listed = false;
        while let Some(length) = marker(&line[start..]) {
            listed = true;
            start += length;
            start = line.len() - line[start..].trim_start_matches([' ', '\t', '>']).len();
        }
        let item = &line.as_bytes()[start..];
        let box_here = matches!(item, [b'[', b' ' | b'x' | b'X' | b'~', b']', ..])
            && item.get(3).is_none_or(u8::is_ascii_whitespace);
        if listed && box_here {
            found.push(at + start);
        }
        at += line.len();
    }
    found
}

/// `body` with the box that stands at `at` of `drawn` set; none when it cannot be told which
/// one that is.
#[must_use]
pub fn ticked(body: &str, drawn: &str, at: usize, checked: bool) -> Option<String> {
    let number = boxes(drawn).iter().position(|one| *one == at)?;
    with_task(body, *boxes(body).get(number)?, checked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_box_is_found_by_its_number() {
        let body = ":tada: ![a](x.png)\n- [ ] one\n  * [x] two\n> 3. [ ] three\nnot - [ ] this";
        let drawn = "🎉 ![a](data:long)\n- [ ] one\n  * [x] two\n> 3. [ ] three\n";
        let at = drawn.find("[ ] three").unwrap();
        let ticked = ticked(body, drawn, at, true).unwrap();
        assert_eq!(ticked, body.replace("[ ] three", "[x] three"));
        assert_eq!(super::ticked(body, drawn, 0, true), None);
        assert_eq!(boxes(body).len(), 3);
    }

    #[test]
    fn a_box_behind_two_markers_is_one_and_a_bracket_in_the_words_is_not() {
        assert_eq!(boxes("- 1. [ ] x"), [5]);
        assert_eq!(boxes("- [ ]x\n[ ] y\n-[ ] z"), []);
    }
}
