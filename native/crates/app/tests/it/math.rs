//! What this app takes for math (Rune's parser, as the app asks it) against what the web app takes
//! (`crates/client/tests/upstream/math.mjs`).

use rune_kit::markdown::{Block, Dialect, Inline, Style, parse_with};
use serde_json::Value;
use talia_native::app::settings::Page;

use crate::appearance;
use crate::window::main_of;
use crate::{scene, settle};

#[test]
fn math_is_typeset_only_when_the_setting_says_so() {
    let mut runtime = scene("links-math");
    assert!(runtime.state.look(false).math);
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .open_settings(Page::Appearance);
    });
    settle(&mut runtime);
    appearance::click(&mut runtime, "set-math-rendering");
    settle(&mut runtime);
    assert!(!main_of(&runtime).device().on("mathRenderingEnabled"));
    assert!(!runtime.state.look(false).math);
    appearance::click(&mut runtime, "set-math-rendering");
    settle(&mut runtime);
    assert!(runtime.state.look(false).math);
}

fn inline(line: &Inline, found: &mut Vec<&'static str>) {
    found.extend(
        line.spans
            .iter()
            .filter(|(_, _, style)| *style == Style::Math)
            .map(|_| "inline"),
    );
}

fn walk(blocks: &[Block], fenced: bool, found: &mut Vec<&'static str>) {
    for block in blocks {
        match block {
            Block::Para(line) | Block::Heading(_, line) => inline(line, found),
            // A display equation is a ```math block to Rune; other fences are code.
            Block::Code(_) if !fenced => found.push("display"),
            Block::List { items, .. } => items.iter().for_each(|item| walk(item, fenced, found)),
            Block::Quote(blocks) => walk(blocks, fenced, found),
            Block::Table(table) => {
                for row in std::iter::once(&table.head).chain(&table.rows) {
                    row.iter().for_each(|cell| inline(cell, found));
                }
            }
            _ => {}
        }
    }
}

/// Where Rune's parser is known to differ. Each is checked to differ still, so that a later Rune
/// that agrees is noticed.
const DIFFERS: &[&str] = &[
    // No math where a letter or digit stands before the `$`.
    "a$x$",
    "5$x$",
    // `$$…$$` inside a line is typeset in the line, not on one of its own.
    "text $$x^2$$ text",
    "see \\[x\\] now",
    // `\\(…\\)` at the very start of a paragraph stays words.
    "\\(a+b\\)",
];

#[test]
fn what_counts_as_math_is_what_the_web_app_counts() {
    let cases: Value = serde_json::from_str(include_str!(
        "../../../client/tests/upstream/expected/math.json"
    ))
    .unwrap();
    let mut differ = Vec::new();
    for case in cases.as_array().unwrap() {
        let words = case["words"].as_str().unwrap();
        let web: Vec<&str> = case["math"]
            .as_array()
            .unwrap()
            .iter()
            .map(|one| one["kind"].as_str().unwrap())
            .collect();
        let mut here = Vec::new();
        let blocks = parse_with(words, Dialect::default().math_allow_suffix(true));
        // ```latex is left as code by a renderer of the app's own.
        let code = words.starts_with("```\n") || words.starts_with("```latex");
        walk(&blocks, code, &mut here);
        if (here != web) != DIFFERS.contains(&words) {
            differ.push(format!("{words:?}: web {web:?}, here {here:?}"));
        }
    }
    assert!(differ.is_empty(), "{}", differ.join("\n"));
}

/// The name of a file that Codex cites is no formula, whatever brackets it has.
#[test]
fn a_cited_file_has_the_name_the_web_app_gives_it() {
    let cases: Value = serde_json::from_str(include_str!(
        "../../../client/tests/upstream/expected/citation_names.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let words = talia_native_client::directives::drawn(case["words"].as_str().unwrap());
        let blocks = parse_with(&words, Dialect::default().math_allow_suffix(true));
        let mut formulas = Vec::new();
        walk(&blocks, false, &mut formulas);
        assert!(formulas.is_empty(), "{words}: {formulas:?}");
        let [Block::Para(line)] = &blocks[..] else {
            panic!("{words}: not one paragraph");
        };
        let name = case["name"].as_str().unwrap();
        assert_eq!(line.text, format!("See {name}."), "{words}");
    }
}
