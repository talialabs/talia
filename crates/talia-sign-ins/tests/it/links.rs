//! The links of Claude's sign-in against upstream's functions
//! (`links.json`, made by `tests/upstream/regenerate.sh`).

use serde_json::{Value, json};
use talia_sign_ins::claude::{printed_url, returns_to_cli, sign_in_url};

fn recorded(list: &str) -> Vec<Value> {
    let recorded: Value = serde_json::from_str(include_str!("../links.json")).unwrap();
    recorded[list].as_array().unwrap().clone()
}

#[test]
fn only_claudes_own_links_are_shown() {
    for case in recorded("lines") {
        let line = case["line"].as_str().unwrap();
        assert_eq!(json!(sign_in_url(line)), case["url"], "{line:?}");
        assert_eq!(
            json!(printed_url(line)),
            case["printed"],
            "printed {line:?}"
        );
    }
}

#[test]
fn a_page_that_returns_to_the_cli_is_told_from_one_that_shows_a_code() {
    for case in recorded("opened") {
        let url = case["url"].as_str().unwrap();
        assert_eq!(json!(returns_to_cli(url)), case["returns"], "{url}");
    }
}
