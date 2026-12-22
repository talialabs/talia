//! Against the redesigned web app's own code: `tests/upstream/quotes.mjs`.

use serde_json::Value;

use super::*;

fn expected() -> Value {
    let recorded = include_str!("../../../tests/upstream/expected/quotes.json");
    serde_json::from_str(recorded).unwrap()
}

fn text(value: &Value) -> String {
    value.as_str().unwrap().to_owned()
}

fn number(value: &Value) -> usize {
    usize::try_from(value.as_u64().unwrap()).unwrap()
}

#[test]
fn a_part_of_a_text_is_told_as_the_web_app_tells_it() {
    for case in expected()["selectors"].as_array().unwrap() {
        let found = selector(&text(&case["text"]), number(&case["from"]), number(&case["to"]));
        let wanted = (!case["selector"].is_null()).then(|| {
            let wanted = &case["selector"];
            Selector {
                text: text(&wanted["text"]),
                start: number(&wanted["start"]),
                end: number(&wanted["end"]),
                prefix: text(&wanted["prefix"]),
                suffix: text(&wanted["suffix"]),
            }
        });
        assert_eq!(found, wanted, "{case}");
    }
}

#[test]
fn the_link_and_the_chip_are_the_web_apps() {
    for case in expected()["links"].as_array().unwrap() {
        let whole = text(&case["text"]);
        let quote = Quote {
            environment: text(&case["environment"]),
            thread: text(&case["thread"]),
            message: text(&case["message"]),
            selector: selector(&whole, 0, whole.len()).unwrap(),
        };
        // Comments are not written here yet.
        if case["comment"].is_null() {
            assert_eq!(quote.link(), text(&case["link"]), "{case}");
            assert_eq!(quote.label(), text(&case["label"]), "{case}");
        }
    }
}

#[test]
fn a_sent_message_shows_its_chips_for_the_links() {
    for case in expected()["links"].as_array().unwrap() {
        let sent = format!("See {} and say.", text(&case["link"]));
        let (words, chips) = shown(&sent);
        let label = text(&case["label"]);
        assert_eq!(words, format!("See {label} and say."), "{case}");
        assert_eq!(&words[chips[0].clone()], label);
    }
    for plain in ["no link", "[Assistant quote](t3-citation://v1/broken", "[a](b)"] {
        assert_eq!(shown(plain), (plain.to_owned(), Vec::new()));
    }
}

#[test]
fn a_selection_is_found_in_the_answer_as_it_is_read() {
    let markdown = "## Why\n\nThe signal **waits** for `two` readings.\n\n- one reading\n- one reading\n\n| Now |\n| --- |\n| 180 m |";
    let part = |text, from, len| Part { text, from, len };
    let sentence = "The signal waits for two readings.";
    let found = selected(markdown, &[part("waits for two", 11, sentence.len())]).unwrap();
    assert_eq!(found.text, "waits for two");
    assert_eq!(found.prefix, "Why The signal ");
    assert_eq!(found.suffix, " readings. one reading one readi");
    // Over two blocks.
    let found = selected(
        markdown,
        &[
            part("readings.", 25, sentence.len()),
            part("one", 0, "one reading".len()),
        ],
    )
    .unwrap();
    assert_eq!(found.text, "readings.\none");
    assert!(selected(markdown, &[part("not there", 0, 9)]).is_none());
    assert!(selected(markdown, &[part("  ", 3, sentence.len())]).is_none());
}
