//! The terminal screen against upstream's (`upstream/make-terminal-fixtures.mjs`).

use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use talia_thread_stream::command_output::Screen;

#[derive(Deserialize)]
struct Case {
    name: String,
    max: usize,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
struct Step {
    chunk: Vec<(String, usize)>,
    text: Value,
    truncated: bool,
    dropped: bool,
    resume: Value,
}

/// A long result is recorded as its length and hash.
fn kept(text: &str) -> Value {
    let units = text.encode_utf16().count();
    if units <= 500 {
        return text.into();
    }
    let hash = Sha256::digest(text.as_bytes());
    let hex: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
    serde_json::json!({ "units": units, "sha256": hex })
}

fn difference(case: &Case) -> Option<String> {
    let mut screen = Screen::bounded(case.max);
    for (number, step) in case.steps.iter().enumerate() {
        let chunk: String = step.chunk.iter().map(|(t, n)| t.repeat(*n)).collect();
        screen.append(&chunk);
        let (text, truncated) = screen.format();
        let ours = (
            kept(&text),
            truncated,
            screen.truncated(),
            kept(&screen.resume_text()),
        );
        let theirs = (
            step.text.clone(),
            step.truncated,
            step.dropped,
            step.resume.clone(),
        );
        if ours != theirs {
            return Some(format!(
                "{} (max {}), step {number}, chunk {:?}\n ours   {ours:?}\n theirs {theirs:?}",
                case.name, case.max, step.chunk
            ));
        }
    }
    None
}

#[test]
fn the_screen_matches_upstreams() -> anyhow::Result<()> {
    let text = match std::env::var("TERMINAL_CASES_FILE") {
        Ok(path) => std::fs::read_to_string(path)?,
        Err(_) => include_str!("../terminal/cases.json").to_owned(),
    };
    let mut differences = Vec::new();
    let mut cases = 0;
    for line in text.lines() {
        let case: Case = serde_json::from_str(line)?;
        cases += 1;
        differences.extend(difference(&case));
    }
    assert!(cases > 100, "only {cases} cases");
    let shown: Vec<&str> = differences.iter().take(5).map(String::as_str).collect();
    assert!(
        differences.is_empty(),
        "{} of {cases} differ\n{}",
        differences.len(),
        shown.join("\n")
    );
    Ok(())
}
