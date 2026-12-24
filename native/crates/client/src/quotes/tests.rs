//! Against the redesigned web app's own code: `tests/upstream/quotes.mjs`.

use serde_json::Value;

use super::*;

fn expected() -> Value {
    let recorded = include_str!("../../tests/upstream/expected/quotes.json");
    serde_json::from_str(recorded).unwrap()
}

fn text(value: &Value) -> String {
    value.as_str().unwrap().to_owned()
}

fn number(value: &Value) -> usize {
    usize::try_from(value.as_u64().unwrap()).unwrap()
}

fn list(value: &Value) -> &[Value] {
    value.as_array().unwrap()
}

fn selector_of(wanted: &Value) -> Selector {
    Selector {
        text: text(&wanted["text"]),
        start: number(&wanted["start"]),
        end: number(&wanted["end"]),
        prefix: text(&wanted["prefix"]),
        suffix: text(&wanted["suffix"]),
    }
}

#[test]
fn a_part_of_a_text_is_told_as_the_web_app_tells_it() {
    for case in list(&expected()["selectors"]) {
        let found = selector(
            &text(&case["text"]),
            number(&case["from"]),
            number(&case["to"]),
        );
        let wanted = (!case["selector"].is_null()).then(|| selector_of(&case["selector"]));
        assert_eq!(found, wanted, "{case}");
    }
}

#[test]
fn the_link_and_the_chip_are_the_web_apps() {
    for case in list(&expected()["links"]) {
        let whole = text(&case["text"]);
        let quote = Quote {
            environment: text(&case["environment"]),
            thread: text(&case["thread"]),
            message: text(&case["message"]),
            selector: selector(&whole, 0, whole.len()).unwrap(),
            comment: None,
        };
        let quote = quote.with_comment(case["comment"].as_str().unwrap_or_default());
        assert_eq!(quote.link(), text(&case["link"]), "{case}");
        assert_eq!(quote.label(), text(&case["label"]), "{case}");
        // And read back. An id's blanks at its ends go.
        let found = collect(&quote.link());
        assert_eq!(found.len(), 1, "{case}");
        assert_eq!(found[0].quote, quote, "{case}");
    }
}

#[test]
fn links_in_a_message_are_read_as_the_web_app_reads_them() {
    for case in list(&expected()["messages"]) {
        let message = text(&case["text"]);
        let found: Vec<_> = collect(&message)
            .into_iter()
            .map(|found| {
                let quote = found.quote;
                serde_json::json!({
                    "start": found.range.start, "end": found.range.end,
                    "environment": quote.environment, "thread": quote.thread,
                    "message": quote.message, "quote": quote.selector.text,
                    "from": quote.selector.start, "to": quote.selector.end,
                    "prefix": quote.selector.prefix, "suffix": quote.selector.suffix,
                    "comment": quote.comment,
                })
            })
            .collect();
        assert_eq!(Value::Array(found), case["found"], "{message}");
        assert_eq!(plain(&message), text(&case["plain"]), "{message}");
    }
}

#[test]
fn context_links_are_read_as_the_web_app_reads_them() {
    for case in list(&expected()["contexts"]) {
        let words = text(&case["text"]);
        let found: Vec<_> = context_links(&words)
            .into_iter()
            .map(|link| {
                serde_json::json!({
                    "start": link.range.start, "end": link.range.end,
                    "kind": link.kind, "id": link.id, "label": link.name(),
                })
            })
            .collect();
        assert_eq!(Value::Array(found), case["found"], "{words}");
    }
}

#[test]
fn cite_puts_the_link_where_the_web_app_puts_it() {
    let expected = expected();
    for case in list(&expected["fields"]) {
        let prompt = text(&case["prompt"]);
        let quote = &collect(&text(&expected["inserted"]))[0].quote;
        let (range, lead, link) = insertion(&prompt, number(&case["at"]), quote);
        let mut result = prompt.clone();
        result.replace_range(range, &format!("{lead}{link} "));
        assert_eq!(result, text(&case["result"]), "{case}");
    }
}

#[test]
fn an_answer_is_read_as_the_page_has_it() {
    for case in list(&expected()["answers"]) {
        let markdown = text(&case["markdown"]);
        assert_eq!(stream::text(&markdown), text(&case["read"]), "{markdown:?}");
        for one in list(&case["selections"]) {
            let drawn: Vec<(String, usize, usize, Vec<usize>)> = list(&one["parts"])
                .iter()
                .map(|part| {
                    let place = list(&part["place"]).iter().map(number).collect();
                    (
                        text(&part["text"]),
                        number(&part["from"]),
                        number(&part["len"]),
                        place,
                    )
                })
                .collect();
            let parts: Vec<Part> = drawn
                .iter()
                .map(|(text, from, len, place)| Part {
                    text,
                    from: *from,
                    len: *len,
                    place,
                })
                .collect();
            let found = selected(&markdown, &parts);
            assert_eq!(
                found,
                Some(selector_of(&one["selector"])),
                "{markdown:?} {one}"
            );
        }
    }
}

/// What is drawn has bytes the Markdown does not, such as the room around code in a line.
#[test]
fn a_part_is_found_though_the_screen_has_more_bytes() {
    let markdown = "Set `delay` to two, then `delay` again.";
    // As drawn with one byte of room on each side of both.
    let found = selected(
        markdown,
        &[Part {
            text: "then",
            from: 23,
            len: 43,
            place: &[0],
        }],
    )
    .unwrap();
    assert_eq!(found.prefix, "Set delay to two, ");
    assert!(selected(markdown, &[]).is_none());
    let nothing = Part {
        text: "not there",
        from: 0,
        len: 9,
        place: &[],
    };
    assert!(selected(markdown, &[nothing]).is_none());
}

#[test]
fn a_card_stands_only_where_an_answer_has_the_link_as_a_link() {
    let link = "[Assistant quote](t3-citation://v1/e/t/m?text=low&start=0&end=3&prefix=&suffix=)";
    assert_eq!(collect(link).len(), 1);
    let words = format!("See {link}.\n\n`{link}`\n\n```\n{link}\n```\n\n| a |\n|---|\n| {link} |");
    let found = linked(&words);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].range.start, 4);
}
