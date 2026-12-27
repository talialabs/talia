//! What an approval card shows, against the web app's own code (`upstream/approval-text.mjs`).

use serde_json::Value;
use talia_native_client::approval_text::{
    Limit, Part, control_pictures, kept, line, named, parts, parts_within, source,
};

fn expected() -> Value {
    serde_json::from_str(include_str!("../upstream/expected/approval-text.json")).expect("json")
}

fn made(pieces: &Value) -> String {
    let pieces = pieces.as_array().expect("pieces");
    let repeat = |piece: &Value| {
        let words = piece[0].as_str().expect("words");
        words.repeat(usize::try_from(piece[1].as_u64().expect("times")).expect("small"))
    };
    pieces.iter().map(repeat).collect()
}

/// As the script tells a long part.
fn short(words: &str) -> String {
    let units: Vec<u16> = words.encode_utf16().collect();
    if units.len() <= 80 {
        return words.to_owned();
    }
    format!(
        "{}…{}#{}",
        String::from_utf16_lossy(&units[..30]),
        String::from_utf16_lossy(&units[units.len() - 30..]),
        units.len()
    )
}

fn told(parts: &[Part]) -> Value {
    let one = |part: &Part| serde_json::json!([short(&part.text), part.named]);
    parts.iter().map(one).collect()
}

fn same(case: &Value, limit: Option<Limit>) {
    let text = made(&case["text"]);
    let shown = match limit {
        Some(limit) => parts_within(&text, limit),
        None => parts(&text),
    };
    assert_eq!(told(&shown.parts), case["parts"], "{}", case["text"]);
    assert_eq!(told(&shown.tail), case["tail"], "{}", case["text"]);
    assert_eq!(
        (shown.shown as u64, shown.hidden as u64, shown.length as u64),
        (
            case["shown"].as_u64().expect("shown"),
            case["hidden"].as_u64().expect("hidden"),
            case["length"].as_u64().expect("length")
        ),
        "{}",
        case["text"]
    );
}

#[test]
fn an_approval_text_is_cut_and_named_as_the_web_app_does() {
    let expected = expected();
    for case in expected["whole"].as_array().expect("cases") {
        same(case, None);
    }
    for case in expected["long"].as_array().expect("cases") {
        same(case, None);
    }
    let small = &expected["small"];
    let of = |key: &str| {
        usize::try_from(small["limit"][key].as_u64().expect("a number")).expect("small")
    };
    let limit = Limit {
        length: of("length"),
        named_runs: of("namedRuns"),
        tail_length: of("tailLength"),
        tail_named_runs: of("tailNamedRuns"),
    };
    for case in small["cases"].as_array().expect("cases") {
        same(case, Some(limit));
    }
}

#[test]
fn the_same_code_points_are_named_as_in_the_web_app() {
    let expected = expected();
    let ranges = |found: Vec<u32>| {
        let mut ranges: Vec<[u32; 2]> = Vec::new();
        for code in found {
            match ranges.last_mut() {
                Some(last) if last[1] + 1 == code => last[1] = code,
                _ => ranges.push([code, code]),
            }
        }
        serde_json::json!(ranges)
    };
    let is_named = |text: &str| named(text) != text;
    let (mut alone, mut pictures, mut bases) = (Vec::new(), Vec::new(), Vec::new());
    for one in (0..=0x10_FFFF).filter_map(char::from_u32) {
        let code = u32::from(one);
        if is_named(&one.to_string()) {
            alone.push(code);
        } else if one != '\u{FE0F}' && !is_named(&format!("{one}\u{FE0F}")) {
            pictures.push(code);
        }
        if !is_named(&format!("{one}\u{1F3FD}\u{200D}\u{1F469}")) {
            bases.push(code);
        }
    }
    assert_eq!(ranges(alone), expected["named"]);
    assert_eq!(ranges(bases), expected["bases"]);
    // Node knows the emoji of a newer Unicode than the `regex` crate: a joiner or a selector
    // beside one of those is named here, which hides nothing.
    let newer = [
        0x1F6D8, 0x1FA8A, 0x1FA8E, 0x1FAC8, 0x1FACD, 0x1FAEA, 0x1FAEF,
    ];
    let theirs = expected["pictures"].as_array().expect("ranges").iter();
    let theirs: Vec<u64> = theirs
        .flat_map(|range| range[0].as_u64().expect("low")..=range[1].as_u64().expect("high"))
        .filter(|code| !newer.contains(code))
        .collect();
    let ours: Vec<u64> = pictures.into_iter().map(u64::from).collect();
    assert_eq!(ours, theirs);
}

/// Marks piled up on one letter would lie over the words of other lines.
#[test]
fn of_many_marks_on_one_letter_the_rest_are_named() {
    let acute = "\u{301}";
    let piled = |marks: usize| format!("rm a{} b", acute.repeat(marks));
    for few in [1, 2, 5] {
        assert_eq!(named(&piled(few)), piled(few));
    }
    let seven = format!("rm a{}U+0301U+0301 b", acute.repeat(5));
    assert_eq!(named(&piled(7)), seven);
    let shown = parts(&piled(7));
    let at = seven.find("U+").expect("a name");
    assert_eq!(
        source(&piled(7), &shown.parts, at..seven.len()),
        "\u{301}\u{301} b"
    );
    // A character in between that is not drawn ends the run, and is named itself.
    let apart = format!("a{0}\u{200B}{0}", acute.repeat(5));
    let told = format!("a{0}U+200B{0}", acute.repeat(5));
    assert_eq!(named(&apart), told);
    // Words of languages that put several marks on a letter: Hebrew with its points and accents,
    // Vietnamese in single marks, Thai, Hindi and Tibetan.
    for word in [
        "\u{5E9}\u{5C1}\u{5BC}\u{5B8}\u{596}\u{5BD}\u{5DD}",
        "e\u{302}\u{301}",
        "\u{E17}\u{E35}\u{E48}",
        "\u{915}\u{94D}\u{937}\u{93F}\u{902}",
        "\u{F56}\u{F66}\u{F92}\u{FB2}\u{F74}\u{F56}\u{F66}",
    ] {
        assert_eq!(named(word), word);
    }
}

#[test]
fn a_selection_of_names_gives_the_characters_themselves() {
    let text = "rm \u{202E}\u{2066}x\u{200B} é\r\n";
    let shown = parts(text);
    let drawn: String = shown.parts.iter().map(|part| part.text.as_str()).collect();
    assert_eq!(drawn, "rm U+202EU+2066xU+200B é\\r\n");
    assert_eq!(source(text, &shown.parts, 0..drawn.len()), text);
    // Half of a name is its whole character.
    let at = drawn.find("2066").expect("the second name");
    assert_eq!(source(text, &shown.parts, at..at + 1), "\u{2066}");
    let at = drawn.find("\\r").expect("the return") + 1;
    assert_eq!(source(text, &shown.parts, at..at + 2), "\r\n");
    assert_eq!(source(text, &shown.parts, 0..2), "rm");
    assert_eq!(source(text, &shown.parts, 3..3), "");
}

#[test]
fn a_long_text_is_read_once_for_all_the_draws_of_its_card() {
    let text = "x\u{200B}".repeat(500_000);
    let first = kept(&text);
    assert!(std::rc::Rc::ptr_eq(&first, &kept(&text)));
    assert_eq!(first.text.parts, parts(&text).parts);
    assert!(!std::rc::Rc::ptr_eq(&first, &kept("another")));
}

#[test]
fn a_rows_command_shows_control_characters_as_the_web_app_does() {
    let controls = expected()["controls"].clone();
    let text = controls[0].as_str().expect("text");
    assert_eq!(control_pictures(text), controls[1].as_str().expect("shown"));
}

#[test]
fn a_line_is_named_and_short() {
    assert_eq!(line("a\u{202E}b\n  c\u{2028}d", 100), "aU+202Eb cU+2028d");
    assert_eq!(line("abcdef", 3), "abc…");
    assert_eq!(line("abc", 3), "abc");
}
