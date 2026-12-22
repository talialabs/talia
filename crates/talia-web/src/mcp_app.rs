//! What goes into an MCP app's document as it is served (`http.ts` with
//! `packages/shared/src/mcpApp.ts`): the theme it starts in, a cookie it can
//! read, and the port the frame's host talks to it over. The scripts are
//! upstream's own, written by `tests/upstream/mcp-app.mjs`.

use std::sync::LazyLock;

use regex::Regex;

/// The most a stored document may be, with room for the policy put into it.
pub(crate) const MAX_STORED: u64 = 5 * 1024 * 1024 + 128 * 1024;

const THEME: &str = include_str!("scripts/mcp-app-theme.html");
const COOKIE: &str = include_str!("scripts/mcp-app-cookie.html");
const DOCUMENT: &str = include_str!("scripts/mcp-app-document.html");
const DOCTYPE: &str = "<!doctype html>";

/// A pattern of JavaScript's, whose `\s` also takes the byte order mark.
fn pattern(pattern: &str) -> Regex {
    let space = r"[\s\x{feff}&&[^\x{85}]]";
    let pattern = pattern.replace(r"\s", space);
    Regex::new(&format!("(?i)^{pattern}")).expect("the pattern is fixed")
}

/// How far the doctype and the stored policy reach: a script goes after them,
/// so that the policy stands before anything that runs.
static AFTER_THEME: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r#"\x{feff}?\s*<!doctype[^>]*>\s*(?:<meta\s+http-equiv="Content-Security-Policy"[^>]*>)?"#,
    )
});
static AFTER_COOKIE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r#"(?:\x{feff}?\s*<!doctype[^>]*>\s*)?(?:<meta http-equiv="Content-Security-Policy" content="[^"]*">)?"#,
    )
});
static AFTER_DOCUMENT: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r#"(?:\x{feff}?\s*<!doctype\s+html\s*>\s*)?(?:<meta http-equiv="Content-Security-Policy" content="[^"]*">)?"#,
    )
});

/// `script` after the first `end` bytes of `html`; a page without what should
/// stand there gets a doctype.
fn put(html: &str, end: usize, script: &str) -> String {
    let (before, after) = html.split_at(end);
    let before = if before.is_empty() { DOCTYPE } else { before };
    format!("{before}{script}{after}")
}

/// The page as it is served, without what binds it to a frame.
pub(crate) fn page(html: &str) -> String {
    let html = match AFTER_THEME.find(html) {
        Some(found) => put(html, found.end(), THEME),
        None => format!("{DOCTYPE}{THEME}{html}"),
    };
    let end = AFTER_COOKIE.find(&html).map_or(0, |found| found.end());
    let (before, after) = html.split_at(end);
    format!("{before}{COOKIE}{after}")
}

/// `injectMcpAppDocumentBootstrap`: for the frame that shows the page. The
/// proof says the frame's host asked for this document.
pub(crate) fn framed(page: &str, proof: Option<&str>) -> String {
    let proof = proof.map_or_else(
        || "null".to_owned(),
        |proof| {
            serde_json::Value::from(proof)
                .to_string()
                .replace('<', "\\u003c")
        },
    );
    let script = DOCUMENT.replacen("\"__PROOF__\"", &proof, 1);
    let end = AFTER_DOCUMENT.find(page).map_or(0, |found| found.end());
    put(page, end, &script)
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn a_document_is_served_as_upstream_serves_it() {
        let text = include_str!("../tests/upstream/expected/mcp-app.json");
        let cases: Vec<Value> = serde_json::from_str(text).unwrap();
        assert!(!cases.is_empty());
        for case in cases {
            let made = page(case["page"].as_str().unwrap());
            assert_eq!(made, case["fetched"].as_str().unwrap(), "{}", case["page"]);
            let framed = framed(&made, case["proof"].as_str());
            assert_eq!(framed, case["framed"].as_str().unwrap(), "{}", case["page"]);
        }
    }
}
