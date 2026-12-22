//! Where the lines of a review's comments sit in a pull request's patch
//! (`pullRequest/pullRequestReviewPosition.ts`).

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};
use talia_git::unquote_patch_path;

static HUNK_HEADER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@").ok());

/// A line as a comment names it: the file, its number, and whether that
/// numbers the head (`new`) or the base.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub(super) struct Line<'a> {
    pub path: &'a str,
    pub line: u64,
    pub new: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Place {
    pub position: Value,
    /// The file's path in the base, where the patch renames it.
    pub old_path: Option<String>,
}

fn header_path(line: &str, prefix: &str) -> Option<String> {
    let rest = line.get(4..).unwrap_or_default();
    let token = rest.split('\t').next().unwrap_or_default();
    let path = if token.starts_with('"') {
        unquote_patch_path(token)
    } else {
        token.to_owned()
    };
    path.strip_prefix(prefix).map(str::to_owned)
}

/// Walks a patch once and finds where each wanted line sits; a line it does
/// not show is not in the answer.
pub(super) fn positions<'a>(patch: &str, wanted: &[Line<'a>]) -> HashMap<Line<'a>, Place> {
    let mut found: HashMap<Line<'a>, Place> = HashMap::new();
    let mut old_path: Option<String> = None;
    let mut renamed_from: Option<String> = None;
    let mut file: Option<String> = None;
    let mut in_hunks = false;
    let (mut old_line, mut new_line) = (0_u64, 0_u64);
    for text in patch.split('\n') {
        let text = text.strip_suffix('\r').unwrap_or(text);
        if text.starts_with("diff --git ") {
            (old_path, renamed_from, file, in_hunks) = (None, None, None, false);
        } else if !in_hunks && text.starts_with("--- ") {
            old_path = header_path(text, "a/");
        } else if !in_hunks && text.starts_with("+++ ") {
            let path = header_path(text, "b/").or_else(|| old_path.clone());
            file = path.filter(|path| wanted.iter().any(|line| line.path == path));
            renamed_from = old_path
                .clone()
                .filter(|old| file.as_ref().is_some_and(|path| path != old));
        } else if text.starts_with("@@") {
            // Every file's hunks count, so another file's `+++ ` source line is
            // never a header.
            let Some(header) = HUNK_HEADER.as_ref().and_then(|it| it.captures(text)) else {
                continue;
            };
            let number = |at: usize| header.get(at).and_then(|it| it.as_str().parse().ok());
            in_hunks = true;
            old_line = number(1).unwrap_or_default();
            new_line = number(3).unwrap_or_default();
        } else if let Some(path) = file.as_deref().filter(|_| in_hunks) {
            let mut fill = |number: u64, new: bool, position: Value| {
                let wanted = wanted
                    .iter()
                    .find(|it| it.path == path && it.line == number && it.new == new);
                if let Some(line) = wanted {
                    found.entry(line.clone()).or_insert_with(|| Place {
                        position,
                        old_path: renamed_from.clone(),
                    });
                }
            };
            if text.starts_with('+') {
                fill(
                    new_line,
                    true,
                    json!({ "kind": "added", "newLine": new_line }),
                );
                new_line += 1;
            } else if text.starts_with('-') {
                fill(
                    old_line,
                    false,
                    json!({ "kind": "deleted", "oldLine": old_line }),
                );
                old_line += 1;
            } else if text.starts_with(' ') {
                let context = |side: &str| json!({ "kind": "context", "oldLine": old_line, "newLine": new_line, "side": side });
                fill(new_line, true, context("right"));
                fill(old_line, false, context("left"));
                old_line += 1;
                new_line += 1;
            }
        }
    }
    found
}
