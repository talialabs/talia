//! A task box of a pull request's description, pressed: which box of the body it is. The words
//! that are drawn are not the body (pictures and `:emoji:` names are rewritten, a long one is
//! cut), so the box is found by its number among the boxes, not by its place.

use crate::file_tools::markdown::with_task;

/// Where the `[` of each task box of `text` is (`- [ ]`, `1. [x]`, also inside a quote).
fn boxes(text: &str) -> Vec<usize> {
    let mut found = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let start = line.len() - line.trim_start_matches([' ', '\t', '>']).len();
        let item = &line[start..];
        let digits = item.len()
            - item
                .trim_start_matches(|one: char| one.is_ascii_digit())
                .len();
        let bullet = if digits > 0 {
            { item[digits..].strip_prefix(['.', ')']) }.map(|_| digits + 1)
        } else {
            item.starts_with(['-', '*', '+']).then_some(1)
        };
        if let Some(bullet) = bullet {
            let after = &item[bullet..];
            let spaces = after.len() - after.trim_start_matches([' ', '\t']).len();
            let marker = after.as_bytes().get(spaces..spaces + 3);
            if spaces > 0 && matches!(marker, Some([b'[', b' ' | b'x' | b'X' | b'~', b']'])) {
                found.push(at + start + bullet + spaces);
            }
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
}
