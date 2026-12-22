use serde::de::DeserializeOwned;
use serde_json::Value;

fn rows<T: DeserializeOwned>(data: &'static str) -> impl Iterator<Item = T> {
    // Read by serde_json: no recorded row holds a lone surrogate.
    data.lines().map(|line| serde_json::from_str(line).unwrap())
}

#[track_caller]
fn all_match(failures: &[String]) {
    assert!(
        failures.is_empty(),
        "{} differ, the first:\n{}",
        failures.len(),
        failures[..failures.len().min(5)].join("\n")
    );
}

#[test]
fn numbers() {
    let mut failures = Vec::new();
    for (bits, expected) in rows::<(String, String)>(include_str!("../data/numbers.jsonl")) {
        let number = f64::from_bits(u64::from_str_radix(&bits, 16).unwrap());
        let got = talia_json::number_to_string(number);
        let written = talia_json::to_string(&number).unwrap();
        let wanted = if number.is_finite() {
            &expected
        } else {
            "null"
        };
        if got != expected || written != wanted {
            failures.push(format!("{bits}: {got} / {written}, not {expected}"));
        }
    }
    all_match(&failures);
}

#[test]
fn strings_with_lone_surrogates() {
    let mut failures = Vec::new();
    for (units, expected) in rows::<(Vec<u16>, String)>(include_str!("../data/strings.jsonl")) {
        let text = talia_json::utf16::string_from_utf16(&units);
        let written = talia_json::to_string(&text).unwrap();
        let back = talia_json::parse(&expected).unwrap();
        if written != expected
            || back.as_str() != Some(text.as_str())
            || !talia_json::utf16::utf16_units(&text).eq(units.iter().copied())
            || talia_json::utf16::to_well_formed(&text) != String::from_utf16_lossy(&units)
        {
            failures.push(format!("{units:?}: {written}, not {expected}"));
        }
    }
    all_match(&failures);
}

#[test]
fn documents() {
    let mut failures = Vec::new();
    let data = include_str!("../data/values.jsonl");
    // The documents hold lone surrogates only as escapes, which stay text
    // here.
    for (text, expected, pretty) in rows::<(String, String, Option<String>)>(data) {
        let value = talia_json::parse(&text).unwrap();
        let got = talia_json::stringify(&value);
        let typed: Value = talia_json::from_str(&text).unwrap();
        let typed = talia_json::stringify(&typed);
        let bytes: Value = talia_json::from_slice(text.as_bytes()).unwrap();
        if got != expected || typed != expected || talia_json::stringify(&bytes) != expected {
            failures.push(format!("{text:?}: {got} / {typed}, not {expected}"));
        }
        if let Some(pretty) = pretty {
            let got = talia_json::stringify_pretty(&value);
            if got != pretty {
                failures.push(format!("{text:?}: {got}, not {pretty}"));
            }
        }
    }
    all_match(&failures);
}

#[test]
fn syntax_errors() {
    let mut failures = Vec::new();
    for (text, expected) in rows::<(String, Option<String>)>(include_str!("../data/errors.jsonl")) {
        let got = talia_json::parse(&text)
            .err()
            .map(|error| talia_json::to_string(error.message()).unwrap());
        if got != expected {
            failures.push(format!("{text:?}: {got:?}, not {expected:?}"));
        }
    }
    all_match(&failures);
}

#[test]
fn lenient_json() {
    let mut failures = Vec::new();
    for (text, expected) in rows::<(String, Option<String>)>(include_str!("../data/lenient.jsonl"))
    {
        let got = talia_json::parse_lenient(&text)
            .ok()
            .map(|value| talia_json::stringify(&value));
        if got != expected {
            failures.push(format!("{text:?}: {got:?}, not {expected:?}"));
        }
    }
    all_match(&failures);
}

#[test]
fn digests() {
    let mut failures = Vec::new();
    for (text, expected) in rows::<(String, String)>(include_str!("../data/digests.jsonl")) {
        let got = talia_json::canonical_digest(&talia_json::parse(&text).unwrap());
        if got != expected {
            failures.push(format!("{text:?}: {got}, not {expected}"));
        }
    }
    all_match(&failures);
}
