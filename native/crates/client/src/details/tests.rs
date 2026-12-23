use serde_json::{Value, json};

use super::*;

fn found(words: &str, all: &mut Vec<Value>) {
    for piece in pieces(words) {
        if let Piece::Details {
            open,
            summary,
            body,
        } = piece
        {
            all.push(json!({ "open": open, "summary": summary }));
            found(body, all);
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
        found(words, &mut all);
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
    let parts = pieces(words);
    assert_eq!(parts.len(), 3);
    assert_eq!(parts[0], Piece::Words("a\n\n"));
    assert!(matches!(&parts[1], Piece::Details { body, .. } if body.trim() == "b"));
    assert_eq!(parts[2], Piece::Words("\nc"));
}
