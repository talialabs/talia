//! Against the redesigned web app's own code: `tests/upstream/writing.mjs`.

use serde_json::Value;

use super::*;

fn expected() -> Value {
    let recorded = include_str!("../../tests/upstream/expected/writing.json");
    serde_json::from_str(recorded).unwrap()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

fn number(value: &Value) -> usize {
    usize::try_from(value.as_u64().unwrap()).unwrap()
}

fn list(value: &Value) -> &[Value] {
    value.as_array().unwrap()
}

/// A field written as `ab|cd`, the caret where the bar is.
fn field(marked: &str) -> (String, usize) {
    let at = marked.find('|').unwrap();
    (marked.replacen('|', "", 1), at)
}

fn marked(words: &str, caret: usize) -> String {
    format!("{}|{}", &words[..caret], &words[caret..])
}

/// Return with Shift held, as the field takes it.
fn broken(words: &str, at: usize) -> (String, usize) {
    match return_in_code(words, at).or_else(|| line_break(words, at)) {
        Some(change) => (change.applied(words), change.caret),
        None => (format!("{}\n{}", &words[..at], &words[at..]), at + 1),
    }
}

#[track_caller]
fn all_same(found: Vec<(String, String, String)>) {
    let wrong: Vec<String> = (found.iter())
        .filter(|(_, got, wanted)| got != wanted)
        .map(|(case, got, wanted)| format!("{case}: {got:?}, the web app {wanted:?}"))
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn what_is_written_is_sent_as_the_web_app_sends_it() {
    let found = list(&expected()["written"])
        .iter()
        .map(|case| {
            let written = text(&case["text"]);
            (
                format!("{written:?}"),
                as_sent(written),
                text(&case["sent"]).to_owned(),
            )
        })
        .collect();
    all_same(found);
}

#[test]
fn a_line_is_broken_in_lists_quotes_and_code_as_in_the_web_app() {
    let expected = expected();
    let mut found = Vec::new();
    for case in list(&expected["breaks"])
        .iter()
        .chain(list(&expected["typed"]))
    {
        let before = text(&case["field"]);
        let (words, at) = field(before);
        found.push((
            format!("{before:?} sent"),
            as_sent(&words),
            text(&case["sent"]).to_owned(),
        ));
        let (after, caret) = broken(&words, at);
        let wanted = text(&case["after"]);
        let wanted_words = wanted.replacen('|', "", 1);
        match before {
            // The web app's editor turns what is typed into a rule with a blank line of its own,
            // and drops the space after an empty checkbox. Both send the same here.
            "text\n---|" => assert_eq!(after, "text\n---\n"),
            "- [ ] a\n  - [ ] |" => assert_eq!(marked(&after, caret), "- [ ] a\n- [ ] |"),
            // Its caret cannot stand on a fence: after the closing one it goes into the code, and
            // on the opening one of an empty block it is already on the block's empty line.
            "```\na\n```|" => assert_eq!(marked(&after, caret), "```\na\n```\n|"),
            "~~~\na\n~~~|" => assert_eq!(marked(&after, caret), "~~~\na\n~~~\n|"),
            "```js|\n```" => assert_eq!(marked(&after, caret), "```js\n|\n```"),
            _ => {
                found.push((
                    format!("{before:?} broken"),
                    as_sent(&after),
                    as_sent(&wanted_words),
                ));
                // Where the web app writes the text anew, the fields differ and the sent does not.
                if as_sent(&after) == after {
                    found.push((
                        format!("{before:?}"),
                        marked(&after, caret),
                        wanted.to_owned(),
                    ));
                }
            }
        }
    }
    all_same(found);
}

#[test]
fn a_paste_is_taken_as_the_web_app_takes_it() {
    let found = list(&expected()["pasted"])
        .iter()
        .filter_map(|case| {
            let before = text(&case["field"]);
            let pasted = text(&case["pasted"]);
            // Its editor keeps a numbered list pasted into a bullet, and a bullet list pasted
            // after an item's words, as lists of their own inside; plain text has no such thing.
            if (before, pasted) == ("- |", "1. a\n2. b") || (before, pasted) == ("- a|", "- b\n- c")
            {
                return None;
            }
            let (words, at) = field(before);
            let after = paste(&words, at, at, pasted).applied(&words);
            let told = format!("{before:?} + {pasted:?}");
            Some((told, as_sent(&after), text(&case["sent"]).to_owned()))
        })
        .collect();
    all_same(found);
}

#[test]
fn the_languages_are_named_found_and_written_as_in_the_web_app() {
    let expected = expected();
    let listed: Vec<(&str, &str)> = (list(&expected["languages"]).iter())
        .map(|one| (text(&one[0]), text(&one[1])))
        .collect();
    assert_eq!(listed, LANGUAGES);
    for case in list(&expected["searches"]) {
        let query = text(&case["query"]);
        let found: Vec<&str> = matching_languages(query).iter().map(|one| one.0).collect();
        let wanted: Vec<&str> = list(&case["ids"]).iter().map(text).collect();
        assert_eq!(found, wanted, "{query:?}");
    }
    for case in list(&expected["infos"]) {
        let info = text(&case["info"]);
        assert_eq!(language_of(info), text(&case["language"]), "{info:?}");
        assert_eq!(
            language_label(language_of(info)),
            text(&case["label"]),
            "{info:?}"
        );
        for (chosen, wanted) in ["", "rust", "python"].into_iter().zip(list(&case["with"])) {
            assert_eq!(
                with_language(info, chosen),
                text(wanted),
                "{info:?} {chosen:?}"
            );
        }
    }
}

#[test]
fn long_pasted_text_becomes_a_file_where_the_web_app_makes_one() {
    let expected = expected();
    for case in list(&expected["pastes"]) {
        let pasted = text(&case["character"]).repeat(number(&case["characters"]));
        let words = "w".repeat(number(&case["length"]));
        let (start, end) = (number(&case["start"]), number(&case["end"]));
        let told = format!(
            "{} of {:?} into {}",
            case["characters"], case["character"], case["length"]
        );
        assert_eq!(
            too_long(&words, start, end, &pasted),
            case["exceeds"].as_bool().unwrap(),
            "{told}"
        );
        let file = becomes_file(&words, start, end, &pasted);
        assert_eq!(file, text(&case["disposition"]) != "inline", "{told}");
    }
    for case in list(&expected["names"]) {
        let taken = list(&case["taken"]).iter().map(text);
        assert_eq!(file_name(taken), text(&case["name"]));
    }
    for case in list(&expected["texts"]) {
        assert_eq!(plain(text(&case["text"])), text(&case["read"]));
    }
}

#[test]
fn a_block_after_its_closing_fence_takes_a_plain_line_break() {
    let (words, at) = field("```\na\n```|\nafter");
    assert_eq!(return_in_code(&words, at), None);
    assert_eq!(line_break(&words, at), None);
    // A fence typed over the one that was put there ends the block once.
    let (words, at) = field("```\na\n```|\n```");
    let change = return_in_code(&words, at).unwrap();
    assert_eq!(
        marked(&change.applied(&words), change.caret),
        "```\na\n```\n|"
    );
}

#[test]
fn the_caret_stays_in_code_that_was_pasted_into() {
    let (words, at) = field("```js\nab|\n```");
    let change = paste(&words, at, at, "x\n```\ny");
    let after = change.applied(&words);
    assert_eq!(marked(&after, change.caret), "````js\nabx\n```\ny|\n````");
}

#[test]
fn renumbering_counts_bytes_as_the_numbers_grow() {
    let (words, at) = field("9. a|\n10. é\n    more é\n11. c");
    let change = line_break(&words, at).unwrap();
    let after = change.applied(&words);
    assert_eq!(
        marked(&after, change.caret),
        "9. a\n10. |\n11. é\n    more é\n12. c"
    );
}

#[test]
fn a_change_keeps_whole_characters() {
    let change = Change::between("aé b", "aè b", 3);
    assert_eq!((change.from, change.to, change.text.as_str()), (1, 3, "è"));
    let change = Change::between("aa", "aaa", 3);
    assert_eq!(change.applied("aa"), "aaa");
}
