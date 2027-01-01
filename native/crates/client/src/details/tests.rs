use serde_json::{Value, json};

use super::*;

fn found(words: &str, level: usize, all: &mut Vec<Value>) {
    for piece in pieces(words, level) {
        if let Piece::Details {
            open,
            summary,
            body,
        } = piece
        {
            all.push(json!({ "open": open, "summary": summary }));
            found(body, level + 1, all);
        }
    }
}

#[test]
fn the_parts_are_those_the_web_app_reads() {
    let cases: Value =
        serde_json::from_str(include_str!("../../tests/upstream/expected/details.json"))
            .unwrap_or_default();
    let cases = cases.as_array().map(Vec::as_slice).unwrap_or_default();
    assert!(cases.len() > 10);
    let mut wrong = Vec::new();
    for case in cases {
        let words = case["words"].as_str().unwrap_or_default();
        let mut all = Vec::new();
        found(words, 0, &mut all);
        if Value::Array(all.clone()) != case["details"] {
            wrong.push(format!(
                "{words:?}: {all:?}, the web app {}",
                case["details"]
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn what_is_around_and_inside_stays_words() {
    let words = "a\n\n<details>\n<summary>s</summary>\n\nb\n\n</details>\nc";
    let parts = pieces(words, 0);
    assert_eq!(parts.len(), 3);
    assert_eq!(parts[0], Piece::Words("a\n\n"));
    assert!(matches!(&parts[1], Piece::Details { body, .. } if body.trim() == "b"));
    assert_eq!(parts[2], Piece::Words("\nc"));
}

/// The words of every piece, as deep as pieces go, and how deep that is.
fn read<'a>(words: &'a str, level: usize, all: &mut Vec<&'a str>) -> usize {
    let mut deepest = level;
    for piece in pieces(words, level) {
        match piece {
            Piece::Words(words) => all.push(words.trim()),
            Piece::Details { body, .. } => deepest = deepest.max(read(body, level + 1, all)),
        }
    }
    deepest
}

#[test]
fn parts_nested_without_end_are_words_from_a_level_on() {
    let reading = std::thread::Builder::new().stack_size(2 << 20);
    let reading = reading.spawn(|| {
        for levels in [LEVELS - 1, LEVELS, LEVELS + 1, 20_000] {
            for close in ["</details>\n", ""] {
                let (open, close) = ("<details>\n".repeat(levels), close.repeat(levels));
                let words = format!("before\n\n{open}deep words\n{close}");
                let mut all = Vec::new();
                assert_eq!(read(&words, 0, &mut all), levels.min(LEVELS));
                assert_eq!(all, ["before", "deep words"], "{levels}");
            }
        }
    });
    reading.expect("started").join().expect("no overflow");
}

/// What is said between the tags stays, also the title of a part that is not one any more.
#[test]
fn beyond_the_last_level_nothing_that_is_said_is_lost() {
    let open = "<details>\n<summary>title</summary>\nwords\n\n".repeat(LEVELS + 2);
    let close = "</details>\nafter\n".repeat(LEVELS + 2);
    let words = format!("{open}{close}");
    let mut all = Vec::new();
    assert_eq!(read(&words, 0, &mut all), LEVELS);
    let count = |said: &str| all.iter().filter(|one| **one == said).count();
    // The titles of the parts themselves are not among the words.
    assert_eq!(count("title"), 2);
    assert_eq!(count("words"), LEVELS + 2);
    assert_eq!(count("after"), LEVELS + 2);
}
