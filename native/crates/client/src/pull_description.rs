//! A task box of a pull request's description, pressed: which box of the body it is. The words
//! that are drawn are not the body (pictures and `:emoji:` names are rewritten, a long one is
//! cut), so the box is found by its number among the boxes, not by its place.

use rune_markdown::{Event, Options, Parser, Tag};

use crate::emoji;
use crate::file_tools::markdown::with_task;
use crate::pictures::held;

/// Where the `[` of each task box of `text` is, as a Markdown reader finds them: none in code or
/// in a comment.
fn boxes(text: &str) -> Vec<usize> {
    Parser::new_ext(text, Options::ENABLE_TASKLISTS)
        .into_offset_iter()
        .filter(|(event, _)| matches!(event, Event::TaskListMarker(_)))
        .map(|(_, range)| range.start)
        .collect()
}

/// The words behind the box at `at`, without the marks of the pictures in them.
fn label(text: &str, at: usize) -> String {
    let line = { text.get(at + 3..) }.and_then(|rest| rest.lines().next());
    emoji::markdown(&held::unmarked(line.unwrap_or_default()))
        .trim()
        .trim_end_matches('…')
        .to_owned()
}

/// What is read of a label: a picture that is drawn in it has lost its address and its link.
fn read(label: &str) -> String {
    let mut out = String::new();
    for event in Parser::new_ext(label, Options::ENABLE_STRIKETHROUGH) {
        match event {
            Event::Start(Tag::Image { .. }) => out.push('\u{FFFC}'),
            Event::Text(words) | Event::Code(words) => out.push_str(&words),
            _ => {}
        }
    }
    out
}

/// `body` with the box that stands at `at` of `drawn` set; none when it cannot be told which
/// one that is: the one of its number has to say the same.
#[must_use]
pub fn ticked(body: &str, drawn: &str, at: usize, checked: bool) -> Option<String> {
    let number = boxes(drawn).iter().position(|one| *one == at)?;
    let place = *boxes(body).get(number)?;
    // What is drawn may be cut short.
    let (own, shown) = (label(body, place), label(drawn, at));
    (own.starts_with(&shown) || read(&own).starts_with(&read(&shown)))
        .then(|| with_task(body, place, checked))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_with_a_picture_in_its_line_is_found() {
        let body = "- [ ] Works ![shot](x.png)\n- [ ] Runs [![](y.png)](z) well";
        let drawn = held::marked(body, &held::held(body));
        assert!(
            !drawn.contains("x.png") && !drawn.contains("(z)"),
            "{drawn}"
        );
        for (line, done) in [("[ ] Works", "[x] Works"), ("[ ] Runs", "[x] Runs")] {
            let ticked = ticked(body, &drawn, drawn.find(line).unwrap(), true);
            assert_eq!(ticked, Some(body.replace(line, done)));
        }
        // Another line's is not.
        let other = drawn.replace("Works", "Breaks");
        assert_eq!(ticked(body, &other, other.find("[ ]").unwrap(), true), None);
    }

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
    fn a_box_behind_two_markers_is_one_and_one_in_a_comment_is_not() {
        assert_eq!(boxes("- 1. [ ] x"), [5]);
        assert_eq!(
            boxes("- [ ]x\n\n[ ] y\n\n<!--\n- [ ] z\n-->\n"),
            Vec::<usize>::new()
        );
    }

    #[test]
    fn a_box_that_says_another_thing_is_left() {
        let body = "- [ ] one\n- [ ] two";
        assert_eq!(ticked(body, "- [ ] two", 2, true), None);
        assert!(ticked(body, "- [ ] o…", 2, true).is_some());
    }
}
