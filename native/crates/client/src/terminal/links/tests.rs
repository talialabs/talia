//! Held against what the web app's package makes of the same lines
//! (`tests/upstream/terminal.mjs`).

use serde_json::{Value, json};

use super::*;

fn expected() -> Value {
    let recorded = include_str!("../../../tests/upstream/expected/terminal.json");
    serde_json::from_str(recorded).unwrap()
}

/// As the recording counts: in letters.
fn record(line: &str, link: &Link) -> Value {
    let at = |byte: usize| line[..byte.min(line.len())].chars().count();
    let mut record = json!({
        "kind": if link.url { "url" } else { "path" },
        "text": link.text,
        "start": at(link.start),
        "end": at(link.end),
    });
    if let Some((text, end)) = &link.fallback {
        record["fallback"] = json!({"text": text, "end": at(*end)});
    }
    if !link.inner.is_empty() {
        record["inner"] = link
            .inner
            .iter()
            .map(|one| self::record(line, one))
            .collect();
    }
    record
}

#[test]
fn a_line_has_the_links_the_web_app_finds_in_it() {
    let cases = expected();
    let cases = cases["links"].as_array().unwrap();
    assert!(cases.len() > 100);
    let mut wrong = Vec::new();
    for case in cases {
        let line = case["line"].as_str().unwrap();
        let folder = case["folder"].as_str();
        let found: Value = extract(line, folder, false)
            .iter()
            .map(|link| record(line, link))
            .collect();
        if found != case["links"] {
            wrong.push(format!("{line:?}: {found} for {}", case["links"]));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_path_points_where_the_web_app_says() {
    let cases = expected();
    let cases = cases["targets"].as_array().unwrap();
    assert!(cases.len() > 100);
    for case in cases {
        let text = case["text"].as_str().unwrap();
        let cwd = case["cwd"].as_str().unwrap();
        let home = case["home"].as_str();
        let target = resolve_target(text, cwd, Some("box"), home);
        assert_eq!(Value::from(target.clone()), case["target"], "{text}");
        assert_eq!(
            metadata_path(&target, cwd).map_or(Value::Null, Value::from),
            case["asked"],
            "{text}"
        );
    }
}
