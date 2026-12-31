//! Whether YAML that somebody else wrote can be read without harm.
//!
//! `yaml-rust2` reads a list in a list by a function that calls itself, and so
//! is the tree it makes taken apart. A skill or an issue template of many
//! thousand `- - -` would outgrow the thread's stack, which ends the whole
//! server. Its aliases are copies: a few lines of them can fill the memory.

use std::collections::HashMap;

use yaml_rust2::parser::{Event, Parser};

/// How deep lists and mappings may nest, those an alias stands for with them.
pub const LEVELS: usize = 128;
/// How many values the aliases of a text may stand for. Upstream's reader has
/// a limit of its own there.
pub const COPIES: usize = 1 << 16;

/// A value that was read.
#[derive(Clone, Copy)]
struct Size {
    /// The lists and mappings inside each other, itself with them.
    levels: usize,
    values: usize,
}

const ONE: Size = Size {
    levels: 0,
    values: 1,
};

/// Whether `text` stays within [`LEVELS`] and [`COPIES`]. One that does not is
/// to be treated as one that is not YAML. True for what is not YAML at all: the
/// reader says so.
#[must_use]
pub fn is_bounded(text: &str) -> bool {
    let mut parser = Parser::new_from_str(text);
    let mut open: Vec<(usize, Size)> = Vec::new();
    let mut anchors: HashMap<usize, Size> = HashMap::new();
    let mut copies = 0;
    loop {
        let (anchor, size) = match parser.next_token() {
            Err(_) | Ok((Event::StreamEnd, _)) => return true,
            Ok((Event::SequenceStart(anchor, _) | Event::MappingStart(anchor, _), _)) => {
                if open.len() >= LEVELS {
                    return false;
                }
                open.push((anchor, Size { levels: 1, ..ONE }));
                continue;
            }
            Ok((Event::SequenceEnd | Event::MappingEnd, _)) => {
                let Some(done) = open.pop() else { continue };
                done
            }
            Ok((Event::Scalar(_, _, anchor, _), _)) => (anchor, ONE),
            Ok((Event::Alias(anchor), _)) => {
                let size = anchors.get(&anchor).copied().unwrap_or(ONE);
                copies += size.values;
                (0, size)
            }
            Ok(_) => continue,
        };
        if open.len() + size.levels > LEVELS || copies > COPIES {
            return false;
        }
        if anchor > 0 {
            anchors.insert(anchor, size);
        }
        if let Some((_, parent)) = open.last_mut() {
            parent.levels = parent.levels.max(size.levels + 1);
            parent.values += size.values;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write;

    use yaml_rust2::YamlLoader;

    use super::*;

    #[test]
    fn what_people_write_is_read() {
        let texts = [
            "",
            "name: lamp\ndescription: Lights a room\n",
            "body:\n  - type: input\n    attributes: { label: Room, options: [a, b] }\n",
            "base: &base { a: 1 }\none: *base\ntwo: *base\n",
            // Not YAML; that is the reader's to say.
            "name: [",
            "one: *nothing",
        ];
        for text in texts {
            assert!(is_bounded(text), "{text}");
        }
    }

    #[test]
    fn lists_nested_without_end_are_not() {
        assert!(is_bounded(&format!("{}a", "- ".repeat(LEVELS))));
        for levels in [LEVELS + 1, 100_000] {
            let list = format!("{}a", "- ".repeat(levels));
            assert!(!is_bounded(&list), "{levels}");
            assert!(
                !is_bounded(&format!("name: lamp\nx:\n  {list}")),
                "{levels}"
            );
        }
    }

    /// Each line stands for the one before it, and so nests one deeper.
    #[test]
    fn aliases_nested_without_end_are_not() {
        let lines = |count: usize, value: &dyn Fn(usize) -> String| {
            let mut text = "a0: &a0 [x]\n".to_owned();
            for at in 1..count {
                writeln!(text, "a{at}: &a{at} {}", value(at - 1)).unwrap();
            }
            text
        };
        let one = |at: usize| format!("[*a{at}]");
        // The mapping that holds the lines is a level itself.
        assert!(is_bounded(&lines(LEVELS - 1, &one)));
        assert!(!is_bounded(&lines(LEVELS, &one)));
        assert!(!is_bounded(&lines(10_000, &one)));
        // Twice the one before: thirty lines are a thousand million values.
        let two = |at: usize| format!("[*a{at}, *a{at}]");
        assert!(is_bounded(&lines(10, &two)));
        assert!(!is_bounded(&lines(30, &two)));
    }

    /// The deepest that is let through, on as much stack as the smallest
    /// thread has.
    #[test]
    fn what_is_let_through_can_be_read() {
        let text = format!("{}a", "- ".repeat(LEVELS));
        assert!(is_bounded(&text));
        let reading = std::thread::Builder::new().stack_size(2 << 20);
        let reading = reading.spawn(move || YamlLoader::load_from_str(&text).unwrap().len());
        assert_eq!(reading.unwrap().join().expect("no overflow"), 1);
    }
}
