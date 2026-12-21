use std::cmp::Ordering;
use std::collections::HashMap;

use talia_json::utf16::{string_from_utf16, utf16_units};
use talia_prims::{collate, js};

use crate::support::{all_match, rows};

type Units = Vec<u16>;
type Strings = (
    Units,
    Units,
    Units,
    Units,
    Units,
    Units,
    Option<String>,
    Option<String>,
    (i64, Option<i64>, Units),
);

#[test]
fn string_operations() {
    let mut failures = Vec::new();
    for (input, trim, start, end, lower, upper, component, uri, (from, to, sliced)) in
        rows::<Strings>(include_str!("../data/strings.jsonl"))
    {
        let text = string_from_utf16(&input);
        let units = |text: &str| utf16_units(text).collect::<Units>();
        let checks = [
            ("trim", units(js::trim(&text)) == trim),
            ("trimStart", units(js::trim_start(&text)) == start),
            ("trimEnd", units(js::trim_end(&text)) == end),
            ("lower", units(&js::to_lower_case(&text)) == lower),
            ("upper", units(&js::to_upper_case(&text)) == upper),
            (
                "component",
                js::encode_uri_component(&text).ok() == component,
            ),
            ("uri", js::encode_uri(&text).ok() == uri),
            ("slice", units(&js::slice(&text, from, to)) == sliced),
            ("length", js::utf16_len(&text) == input.len()),
        ];
        for (what, matches) in checks {
            if !matches {
                failures.push(format!("{what} of {input:?} ({from}, {to:?})"));
            }
        }
    }
    all_match(&failures);
}

#[test]
fn uri_decoding() {
    let mut failures = Vec::new();
    for (text, expected) in rows::<(String, Option<String>)>(include_str!("../data/decode.jsonl")) {
        let got = js::decode_uri_component(&text).ok();
        if got != expected {
            failures.push(format!("{text:?}: {got:?}, not {expected:?}"));
        }
    }
    all_match(&failures);
}

#[test]
fn case_of_every_code_point() {
    let cases: HashMap<u32, (String, String)> =
        rows::<(u32, String, String)>(include_str!("../data/case.jsonl"))
            .map(|(cp, lower, upper)| (cp, (lower, upper)))
            .collect();
    let mut failures = Vec::new();
    for ch in '\0'..=char::MAX {
        let same = ch.to_string();
        let (lower, upper) = cases
            .get(&u32::from(ch))
            .map_or((&same, &same), |(lower, upper)| (lower, upper));
        if js::to_lower_case(&same) != *lower || js::to_upper_case(&same) != *upper {
            failures.push(format!("U+{:04X}", u32::from(ch)));
        }
    }
    all_match(&failures);
}

#[test]
fn collation() {
    let sign = |order: Ordering| order as i8;
    let mut failures = Vec::new();
    for (left, right, plain, numeric, base) in
        rows::<(String, String, i8, i8, i8)>(include_str!("../data/collate.jsonl"))
    {
        let got = [
            sign(collate::locale_compare(&left, &right)),
            sign(collate::locale_compare_numeric(&left, &right)),
            sign(collate::locale_compare_base(&left, &right)),
        ];
        if got != [plain, numeric, base] {
            failures.push(format!(
                "{left:?} {right:?}: {got:?}, not {:?}",
                [plain, numeric, base]
            ));
        }
    }
    all_match(&failures);
}
