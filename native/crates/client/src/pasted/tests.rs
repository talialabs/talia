use super::*;

const EXPECTED: &str = include_str!("../../tests/upstream/expected/pasted.json");

/// A text of the file, without the marks that keep its keys from looking like keys.
fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().replace('\u{b7}', "")
}

fn secret(found: &Value) -> Option<Secret> {
    (!found.is_null()).then(|| Secret {
        value: text(&found["value"]),
        name: text(&found["name"]),
    })
}

fn paste(found: &Value) -> Option<Paste> {
    let lines = found["lines"].as_array()?.iter().filter_map(|line| {
        Some(Line {
            secret: secret(line)?,
            text: text(&line["text"]),
        })
    });
    Some(Paste {
        lines: lines.collect(),
        rest: text(&found["rest"]),
    })
}

fn cases<'a>(all: &'a Value, name: &str) -> &'a [Value] {
    all[name].as_array().map_or(&[], Vec::as_slice)
}

/// What the web app's own code says of the same texts (`tests/upstream/pasted.mjs`).
#[test]
fn keys_are_recognised_as_by_the_web_app() {
    let all: Value = serde_json::from_str(EXPECTED).unwrap();
    assert!(cases(&all, "texts").len() > 150);
    let mut wrong = Vec::new();
    // Told by their place: a failure does not print what a text holds.
    for (index, case) in cases(&all, "texts").iter().enumerate() {
        if detect(&text(&case["text"])) != secret(&case["found"]) {
            wrong.push(("texts", index));
        }
    }
    for (index, case) in cases(&all, "pastes").iter().enumerate() {
        if detect_lines(&text(&case["text"]), |_| false) != paste(&case["found"]) {
            wrong.push(("pastes", index));
        }
    }
    for (index, case) in cases(&all, "edits").iter().enumerate() {
        let next = text(&case["next"]);
        let found = in_edit(&text(&case["previous"]), &next, |_| false);
        let found = found.map(|(range, paste)| (next[range].to_owned(), paste));
        let expected = paste(&case["found"]).map(|paste| (text(&case["found"]["inserted"]), paste));
        if found != expected {
            wrong.push(("edits", index));
        }
    }
    for (index, case) in cases(&all, "names").iter().enumerate() {
        let problem = name_problem(&text(&case["name"]), ["taken"]).map(|problem| match problem {
            NameProblem::Invalid => "invalid",
            NameProblem::Taken => "taken",
        });
        if problem != case["problem"].as_str() {
            wrong.push(("names", index));
        }
    }
    for (index, case) in cases(&all, "references").iter().enumerate() {
        let words = text(&case["text"]);
        let found = references(&words).into_iter().map(|one| {
            let whole = words[one.range].to_owned();
            (one.name.to_owned(), one.file.to_owned(), whole)
        });
        let expected = cases(case, "found").iter().map(|one| {
            let name = one["name"].as_str().unwrap_or_default().to_owned();
            (name, text(&one["file"]), text(&one["whole"]))
        });
        if found.collect::<Vec<_>>() != expected.collect::<Vec<_>>() {
            wrong.push(("references", index));
        }
    }
    assert_eq!(wrong, []);
}

/// An invented key with the shape of a GitHub token.
fn invented() -> String {
    format!("ghp_{}", "aQZ7".repeat(9))
}

#[test]
fn no_value_is_printed() {
    let key = invented();
    let paste = detect_lines(&format!("A={key}"), |_| false).unwrap();
    let printed = format!("{:?} {:?}", paste.lines, detect(&key));
    assert!(!printed.contains("aQZ7"));
    let call = format!("{:?}", store("thread-1", &key));
    assert!(!call.contains("aQZ7"));
}

#[test]
fn a_value_that_was_left_in_stays() {
    let key = invented();
    assert_eq!(detect_lines(&key, |value| value == key), None);
    assert_eq!(in_edit("", &key, |value| value == key), None);
}

#[test]
fn a_saved_key_is_shown_as_its_name() {
    let file = format!("/x/secrets/files/{}", "0".repeat(32));
    let words = format!("use {} now", reference("API_KEY", &file));
    assert_eq!(named(&words), "use API_KEY now");
}
