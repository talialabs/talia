//! A notebook reads as upstream's `openNotebook` reads it (tests/upstream/notebook.mjs).

use base64::Engine as _;
use serde_json::{Value, json};
use talia_native_client::file_tools::notebook::{Kind, Output, Refused, read};

#[test]
fn a_notebook_reads_as_the_web_app_reads_it() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/notebook.json")).expect("json");
    for case in &cases {
        let name = case["name"].as_str().expect("a name");
        let found = read(case["file"].as_str().expect("a file"));
        if let Some(code) = case["refused"].as_str() {
            assert_eq!(code, "notebook-unsupported", "{name}");
            assert_eq!(found, Err(Refused::Unsupported), "{name}");
            continue;
        }
        let found = found.unwrap_or_else(|why| panic!("{name}: {why:?}"));
        assert_eq!(case["language"], found.language.as_str(), "{name}");
        let cells = case["cells"].as_array().expect("cells");
        assert_eq!(cells.len(), found.cells.len(), "{name}");
        for (cell, found) in cells.iter().zip(&found.cells) {
            let kind = match found.kind {
                Kind::Code => "code",
                Kind::Markdown => "markdown",
                Kind::Raw => "raw",
            };
            assert_eq!(cell["kind"], kind, "{name}");
            assert_eq!(cell["source"], found.source.as_str(), "{name}");
            let outputs = cell["outputs"].as_array().expect("outputs");
            assert_eq!(outputs.len(), found.outputs.len(), "{name}: {found:?}");
            for (output, found) in outputs.iter().zip(&found.outputs) {
                let words = output["text"].as_str().expect("its words");
                match (output["kind"].as_str().expect("its kind"), found) {
                    ("text", Output::Text(text)) => assert_eq!(text, words, "{name}"),
                    ("image", Output::Image(bytes)) => {
                        let base64 = words.split_once(',').expect("a data address").1;
                        let want = base64::engine::general_purpose::STANDARD
                            .decode(base64)
                            .expect("base64");
                        assert_eq!(bytes, &want, "{name}");
                    }
                    // No frame to draw HTML in: the plain form beside it, or a note.
                    ("html", Output::Text(text)) => assert_eq!(text, "12", "{name}"),
                    ("html", Output::Html) => assert_eq!(words, "<b>x</b>", "{name}"),
                    (kind, found) => panic!("{name}: {kind} read as {found:?}"),
                }
            }
        }
    }
}

#[test]
fn a_notebook_past_a_limit_says_which() {
    let book = |cells: Value| json!({"nbformat": 4, "metadata": {}, "cells": cells}).to_string();
    let many = book(Value::Array(vec![json!({}); 501]));
    assert_eq!(read(&many), Err(Refused::Unsupported));
    let long = book(json!([{"cell_type": "code", "source": "x".repeat(256_001)}]));
    assert_eq!(read(&long), Err(Refused::TooLarge));
    let one = json!({"output_type": "display_data", "data": {"text/plain": "1"}});
    let crowded = book(json!([{"cell_type": "code", "outputs": vec![one; 101]}]));
    assert_eq!(read(&crowded), Err(Refused::TooManyOutputs));
    assert_eq!(read("not a notebook"), Err(Refused::Unsupported));
}
