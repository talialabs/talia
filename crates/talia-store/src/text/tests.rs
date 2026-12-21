//! Against upstream's own functions, on the inputs and answers that
//! upstream/make-text-fixtures.mjs recorded.

use super::*;
use crate::json::Node;

fn cases(fixture: &str) -> Vec<(String, Option<String>)> {
    serde_json::from_str(fixture).unwrap()
}

fn compare(fixture: &str, port: impl Fn(&str) -> Option<String>) {
    let wrong: Vec<_> = cases(fixture)
        .into_iter()
        .filter_map(|(input, expected)| {
            let actual = port(&input);
            (actual != expected).then_some((input, expected, actual))
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "{} differ, first (input, upstream, talia): {:?}",
        wrong.len(),
        &wrong[..wrong.len().min(3)]
    );
}

#[test]
fn search_text_reads_as_upstream_reads_it() {
    compare(
        include_str!("../../tests/fixtures/search-text.json"),
        readable_search_text,
    );
}

#[test]
fn cjk_pairs_match_upstream() {
    compare(
        include_str!("../../tests/fixtures/cjk-pairs.json"),
        cjk_search_pairs,
    );
}

#[test]
fn image_bytes_are_stripped_as_upstream_strips_them() {
    compare(
        include_str!("../../tests/fixtures/tool-images.json"),
        |item| {
            let item = Node::parse(item).unwrap();
            strip_item_image_bytes(&item).map(|stripped| stripped.to_text())
        },
    );
}
